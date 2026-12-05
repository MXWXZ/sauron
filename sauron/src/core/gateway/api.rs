use std::{collections::HashMap, sync::Arc, time::Duration};

use actix_cloud::{
    actix_web::{
        HttpMessage as _, HttpRequest, HttpResponse,
        http::StatusCode,
        web::{Bytes, Data, ReqData},
    },
    chrono::{DateTime, Utc},
    memorydb::MemoryDB,
    response::RspResult,
    state::GlobalState,
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use futures_util::future::join_all;
use serde_json::Value;

use crate::{
    api::{Request, Sauron},
    core::{
        billing,
        conversion::{self, Conversion},
        entity::{
            billing::OverLimit,
            router_policies,
            upstream_llms::{self, Endpoint},
        },
        gateway::{
            error::{GatewayError, complete_error, error_protocol},
            logging::{self, RequestLogContext},
            models::{ModelList, collect_models},
            policy::{
                CelVariables, PolicyDecision, condition_matches, evaluate_policy,
                orders_with_optimize, parse_target, references_optimize,
            },
            scheduler::{ScheduleRequest, SchedulerLoad},
            session::{self, SessionRoute},
            upstream,
        },
        request_log::{AwakedLog, CompletedLog, QueuedLog, service::RequestLogService},
        route_cache::{self, UpstreamAttempt, service::RouteCacheService},
        setting::{REQUEST_SESSION_TTL, service::SettingService},
        upstream_health, upstream_limit,
    },
};

/// Fallback for unknown gateway paths: an authenticated, request-logged 404.
pub(crate) async fn gateway_not_found() -> HttpResponse {
    HttpResponse::NotFound().finish()
}

/// `GET /openai/models` and `GET /anthropic/models`: the deduplicated model
/// schemas of the enabled policies authorized to the calling key.
pub(crate) async fn list_models(
    req: ReqData<Request>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<HttpResponse> {
    let vkid = req.token.vkid.unwrap();
    let policies = RouteCacheService::new(&sauron.db.conn, global.memorydb.clone(), &sauron.cel)
        .snapshot(vkid)
        .await?
        .unwrap_or_default();
    let models = collect_models(policies);
    Ok(HttpResponse::Ok().json(ModelList {
        object: "list",
        data: models,
    }))
}

/// Resolved upstream route of a gateway request.
struct ResolvedRoute {
    upstream: upstream_llms::Model,
    /// Request endpoint to upstream endpoint mapping for this candidate.
    conversion: Conversion,
    /// Model that replaces the client-requested model; `None` passes the
    /// client model through unchanged.
    model: Option<String>,
    /// Router policy that produced the route, absent only on legacy session
    /// cache entries without policy information.
    policy: Option<(HyUuid, String)>,
    /// Fingerprint of the routing policy configuration, used to invalidate
    /// the session route when the policy changes.
    policy_version: Option<String>,
}

/// Result of resolving the route of a gateway request.
enum RouteOutcome {
    /// Resolved routes in target order; the caller uses the first one.
    Route(Vec<ResolvedRoute>),
    Reject,
    /// Every usable candidate was blocked by a spending limit.
    RateLimited(String),
    /// Every candidate exists but is temporarily unavailable (cooling down or
    /// disabled).
    TemporarilyUnavailable(String),
    /// No policy matched or no target exists.
    NotFound,
}

/// Inputs of [`resolve_route`].
struct RouteQuery<'a> {
    vkid: HyUuid,
    model: &'a str,
    headers: &'a HashMap<String, String>,
    session_id: Option<&'a str>,
    session_ttl: Option<Duration>,
}

/// Generate the actix handler of one gateway endpoint.
macro_rules! gateway_handler {
    ($(#[$meta:meta])* $name:ident, $endpoint:expr) => {
        $(#[$meta])*
        pub(crate) async fn $name(
            req: HttpRequest,
            request: ReqData<Request>,
            sauron: Data<Sauron>,
            global: Data<GlobalState>,
            body: Bytes,
        ) -> RspResult<HttpResponse> {
            gateway_messages($endpoint, req, request, sauron, global, body).await
        }
    };
}

gateway_handler!(
    /// Handler of `POST /anthropic/messages`.
    anthropic_messages,
    Endpoint::AnthropicMessages
);

gateway_handler!(
    /// Handler of `POST /anthropic/messages/count_tokens`.
    anthropic_count_tokens,
    Endpoint::AnthropicCountTokens
);

gateway_handler!(
    /// Handler of `POST /openai/chat/completions`.
    openai_chat_completions,
    Endpoint::OpenAiChatCompletions
);

gateway_handler!(
    /// Handler of `POST /openai/responses`.
    openai_responses,
    Endpoint::OpenAiResponses
);

/// Shared gateway handler: parse the model, resolve candidates (session cache
/// first, then policies), and forward them in order with a child request log
/// per retry. Caches the successful route and returns the last response when
/// every candidate fails.
async fn gateway_messages(
    endpoint: Endpoint,
    req: HttpRequest,
    request: ReqData<Request>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
    body: Bytes,
) -> RspResult<HttpResponse> {
    let mut log = req
        .extensions()
        .get::<RequestLogContext>()
        .cloned()
        .unwrap();
    let error_protocol = error_protocol(endpoint);
    log.body_request(&body).await;
    let payload: Value = match serde_json::from_slice::<Value>(&body) {
        Ok(value) if value.is_object() => value,
        Ok(_) => {
            return Ok(complete_error(
                error_protocol,
                GatewayError::InvalidRequest("request body: must be a JSON object".to_owned()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        Err(err) => {
            return Ok(complete_error(
                error_protocol,
                GatewayError::InvalidRequest(err.to_string()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
    };
    let model = match payload.get("model") {
        Some(Value::String(model)) if !model.is_empty() => model.clone(),
        Some(Value::String(_)) => {
            return Ok(complete_error(
                error_protocol,
                GatewayError::InvalidRequest("model: must not be empty".to_owned()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        Some(_) => {
            return Ok(complete_error(
                error_protocol,
                GatewayError::InvalidRequest("model: must be a string".to_owned()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        None => {
            return Ok(complete_error(
                error_protocol,
                GatewayError::InvalidRequest("model: missing field".to_owned()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
    };
    let stream = endpoint.is_generation()
        && payload
            .get("stream")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let vkid = request.token.vkid.unwrap();
    let mut priority = request.token.priority;
    if request.token.quota.daily.is_some() || request.token.quota.monthly.is_some() {
        match billing::virtual_key_over_quota(
            &sauron.db.conn,
            vkid,
            &request.token.quota,
            Utc::now(),
        )
        .await
        {
            Ok(Some(over)) => match request.token.quota.over_limit {
                OverLimit::Reject => {
                    record_routing_failure(&sauron, &global, &log, endpoint, &model, stream).await;
                    return Ok(complete_error(
                        error_protocol,
                        GatewayError::RateLimited(format!(
                            "virtual key quota exceeded; resets at {}",
                            over.reset_at.to_rfc3339()
                        )),
                        &req,
                        &request,
                        &sauron,
                        &global,
                        &log,
                    )
                    .await);
                }
                OverLimit::Degrade => {
                    priority = request
                        .token
                        .quota
                        .degraded_priority
                        .unwrap_or_else(|| priority.saturating_add(1000));
                }
            },
            Ok(None) => {}
            Err(err) => {
                warn!(
                    vkid = %vkid,
                    error = %err,
                    "failed to read virtual key quota, allowing request"
                );
            }
        }
    }
    let vkey_quota = request.token.quota.clone();
    let headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_owned(), value.to_owned()))
        })
        .collect();
    let session_id = session::extract_session_id(req.headers());
    // Only requests carrying a session id need the session TTL.
    let session_ttl = match session_id {
        Some(_) => Some(
            SettingService::new(&sauron.db.conn)
                .get_cached(&global.memorydb, &REQUEST_SESSION_TTL)
                .await?,
        ),
        None => None,
    };
    let mut routes = match resolve_route(
        &sauron,
        &global.memorydb,
        endpoint,
        RouteQuery {
            vkid,
            model: &model,
            headers: &headers,
            session_id: session_id.as_deref(),
            session_ttl,
        },
    )
    .await?
    {
        RouteOutcome::Route(routes) => routes.into_iter().peekable(),
        RouteOutcome::Reject => {
            record_routing_failure(&sauron, &global, &log, endpoint, &model, stream).await;
            return Ok(complete_error(
                error_protocol,
                GatewayError::ModelForbidden(model.clone()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        RouteOutcome::RateLimited(message) => {
            record_routing_failure(&sauron, &global, &log, endpoint, &model, stream).await;
            return Ok(complete_error(
                error_protocol,
                GatewayError::RateLimited(message),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        RouteOutcome::TemporarilyUnavailable(message) => {
            record_routing_failure(&sauron, &global, &log, endpoint, &model, stream).await;
            return Ok(complete_error(
                error_protocol,
                GatewayError::Unavailable(message),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
        RouteOutcome::NotFound => {
            record_routing_failure(&sauron, &global, &log, endpoint, &model, stream).await;
            return Ok(complete_error(
                error_protocol,
                GatewayError::ModelNotFound(model.clone()),
                &req,
                &request,
                &sauron,
                &global,
                &log,
            )
            .await);
        }
    };

    // Retries reuse the parsed payload; only the last attempt consumes it.
    let mut payload = Some(payload);

    loop {
        let mut route = routes.next().expect("resolved route list is empty");
        log.body_set_ttl(route.upstream.timeout).await;
        log.set_cache_ttl(route.upstream.timeout);
        let upstream_model = route.model.clone().unwrap_or_else(|| model.clone());
        let attempt_payload = if routes.peek().is_some() {
            payload
                .clone()
                .expect("payload is present while candidates remain")
        } else {
            payload
                .take()
                .expect("payload is consumed on the last attempt")
        };
        let session_route = SessionRoute {
            upstream_llm_id: route.upstream.id,
            upstream_llm_name: route.upstream.name.clone(),
            upstream_model: route.model.clone(),
            upstream_endpoint: Some(route.conversion.upstream),
            router_policy_id: route.policy.as_ref().map(|(id, _)| *id),
            router_policy_name: route.policy.as_ref().map(|(_, name)| name.clone()),
            router_policy_version: route.policy_version.clone(),
        };
        let session_cache = if stream {
            session_id
                .as_ref()
                .zip(session_ttl)
                .map(|(session_id, ttl)| upstream::SessionCache {
                    request_endpoint: endpoint,
                    vkid,
                    session_id: session_id.clone(),
                    route: session_route.clone(),
                    ttl,
                })
        } else {
            None
        };
        let parse_ms = log.parse_ms();
        let data = QueuedLog {
            model: Some(model.clone()),
            upstream_model: Some(upstream_model.clone()),
            request_endpoint: Some(route.conversion.request.as_str().to_owned()),
            upstream_endpoint: Some(route.conversion.upstream.as_str().to_owned()),
            router_policy_id: route.policy.as_ref().map(|(id, _)| *id),
            router_policy_name: route.policy.as_ref().map(|(_, name)| name.clone()),
            upstream_llm_id: Some(route.upstream.id),
            upstream_llm_name: Some(route.upstream.name.clone()),
            stream,
            parse_ms,
        };
        queue_log(&sauron, &global, &log, data).await;

        // A slot may be held for at most the upstream timeout plus three
        // seconds; the lease also covers crashed instances.
        let lease = Duration::from_secs(u64::try_from(route.upstream.timeout).unwrap_or(0))
            .saturating_add(Duration::from_secs(3));
        let slot = match sauron
            .scheduler
            .wait(ScheduleRequest::new(
                priority,
                route.upstream.id,
                route.upstream.max_concurrency,
                lease,
            ))
            .await
        {
            Ok(slot) => slot,
            Err(err) => {
                warn!(
                    upstream = %route.upstream.name,
                    error = %err,
                    "gateway scheduler unavailable"
                );
                return Ok(complete_error(
                    error_protocol,
                    GatewayError::Unavailable("scheduler unavailable".to_owned()),
                    &req,
                    &request,
                    &sauron,
                    &global,
                    &log,
                )
                .await);
            }
        };
        let started_at = Utc::now();
        let queue_ms = log.queue_ms();
        log.mark_awaked();
        if let Err(err) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
            .mark_awaked(log.id(), AwakedLog { queue_ms }, log.cache_ttl())
            .await
        {
            warn!(
                id = %log.id(),
                error = %err,
                "failed to mark gateway request log awaked"
            );
        }

        let (response, success, streaming, usage) = match upstream::forward(
            &sauron,
            &global,
            upstream::ForwardRequest {
                upstream: &route.upstream,
                model: &upstream_model,
                payload: attempt_payload,
                conversion: route.conversion,
                headers: &headers,
                stream,
                log: &log,
                vkey_id: vkid,
                vkey_quota: &vkey_quota,
                started_at,
                session: session_cache,
                lease: slot,
            },
        )
        .await
        {
            Ok(upstream::ForwardOutcome::Success { response, usage }) => {
                record_upstream_attempt(
                    &sauron.db.conn,
                    &global.memorydb,
                    &mut route.upstream,
                    UpstreamAttempt::Success,
                )
                .await;
                (response, true, false, Some(usage))
            }
            Ok(upstream::ForwardOutcome::Streaming(response)) => (response, true, true, None),
            Ok(upstream::ForwardOutcome::Failure { response, error }) => {
                let status = response.status();
                let error = error.trim();
                let error = if error.is_empty() {
                    status.to_string()
                } else {
                    format!("{status}: {error}")
                };
                // A 400 means the upstream rejected the client's request, not
                // that the upstream itself is failing.
                let attempt = if status == StatusCode::BAD_REQUEST {
                    UpstreamAttempt::ClientError {
                        error: error.clone(),
                    }
                } else {
                    UpstreamAttempt::Failure {
                        error: error.clone(),
                    }
                };
                record_upstream_attempt(
                    &sauron.db.conn,
                    &global.memorydb,
                    &mut route.upstream,
                    attempt,
                )
                .await;
                let data = CompletedLog {
                    status_code: Some(i32::from(status.as_u16())),
                    error: Some(error),
                    output_ms: log.failure_ms(),
                    ..Default::default()
                };
                let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
                if let Err(err) = log.mark_completed(&service, data).await {
                    warn!(
                        id = %log.id(),
                        error = %err,
                        "failed to complete gateway request log"
                    );
                }
                (response, false, false, None)
            }
            Err(err) => {
                let upstream::ForwardError { error, counted } = err;
                if counted {
                    record_upstream_attempt(
                        &sauron.db.conn,
                        &global.memorydb,
                        &mut route.upstream,
                        UpstreamAttempt::Failure {
                            error: error.to_string(),
                        },
                    )
                    .await;
                }
                (
                    complete_error(
                        error_protocol,
                        error,
                        &req,
                        &request,
                        &sauron,
                        &global,
                        &log,
                    )
                    .await,
                    false,
                    false,
                    None,
                )
            }
        };

        if success {
            // A streamed response caches its session when the body ends.
            if !streaming
                && let (Some(session_id), Some(session_ttl)) = (session_id.as_deref(), session_ttl)
                && let Err(err) = session::set(
                    &global.memorydb,
                    endpoint,
                    vkid,
                    session_id,
                    &session_route,
                    session_ttl,
                )
                .await
            {
                warn!(error = %err, "failed to cache gateway session route");
            }
            // A streamed response completes its log when the body ends.
            if !streaming {
                let output_ms = log.output_ms();
                let usage = usage.expect("buffered success is missing usage");
                let cost = usage.cost(&route.upstream.pricing, &upstream_model, started_at);
                let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
                if let Err(err) = log
                    .mark_completed(
                        &service,
                        CompletedLog {
                            status_code: Some(i32::from(response.status().as_u16())),
                            stop_reason: usage.stop_reason,
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            cached_tokens: usage.cached_tokens,
                            cost,
                            output_ms,
                            ..Default::default()
                        },
                    )
                    .await
                {
                    warn!(
                        id = %log.id(),
                        error = %err,
                        "failed to complete gateway request log"
                    );
                }
                if let Some(cost) = cost {
                    let db = sauron.db.conn.clone();
                    let upstream_id = route.upstream.id;
                    let upstream_quota = route.upstream.quota.clone();
                    let quota = vkey_quota.clone();
                    drop(actix_cloud::tokio::spawn(async move {
                        if let Err(err) = billing::record_usage(
                            &db,
                            vkid,
                            &quota,
                            upstream_id,
                            &upstream_quota,
                            cost,
                            started_at,
                        )
                        .await
                        {
                            warn!(
                                upstream = %upstream_id,
                                error = %err,
                                "failed to record gateway usage"
                            );
                        }
                    }));
                }
            }
            return Ok(response);
        }
        if routes.peek().is_none() {
            return Ok(response);
        }
        match logging::create_retry_log(
            &req,
            &request,
            &sauron,
            &global,
            log.id(),
            log.body_config(),
        )
        .await
        {
            Some(retry_log) => log = retry_log,
            None => return Ok(response),
        }
    }
}

/// Resolve the upstream route candidates for `model` and `endpoint`.
///
/// A valid session route is reused first; otherwise policies are evaluated in
/// priority order (`reject` stops, `continue` falls through, the first policy
/// with usable targets supplies the list). Targets are `<upstream>.<model>` or
/// `<upstream>`; unusable targets are skipped and `native_first` puts native
/// candidates before converted ones.
async fn resolve_route(
    sauron: &Sauron,
    memorydb: &Arc<dyn MemoryDB>,
    endpoint: Endpoint,
    query: RouteQuery<'_>,
) -> RspResult<RouteOutcome> {
    let RouteQuery {
        vkid,
        model,
        headers,
        session_id,
        session_ttl,
    } = query;
    let now = Utc::now();
    let cache = RouteCacheService::new(&sauron.db.conn, memorydb.clone(), &sauron.cel);
    let mut cost_limited: Option<String> = None;
    let mut unavailable: Option<String> = None;
    if let (Some(session_id), Some(session_ttl)) = (session_id, session_ttl) {
        // A cache failure must not fail the request; route from policies as if
        // there were no cached session route.
        let session = match session::get(memorydb, endpoint, vkid, session_id, session_ttl).await {
            Ok(route) => route,
            Err(err) => {
                warn!(error = %err, "gateway session cache read failed, treating as miss");
                None
            }
        };
        if let Some(route) = session {
            // The session route stays valid only while its policy is still
            // authorized to the key, enabled, unchanged, and its upstream
            // still supports the cached upstream endpoint.
            let policy = match route.router_policy_id {
                Some(id) => cache.authorized_policy(vkid, id).await?,
                None => None,
            };
            if let Some(policy) = policy {
                let version = session::policy_version(&policy);
                let policy_unchanged = route
                    .router_policy_version
                    .as_deref()
                    .is_none_or(|stored| stored == version);
                let cached_upstream = route.upstream_endpoint.unwrap_or(endpoint);
                let cached_model = route.upstream_model.as_deref().unwrap_or(model);
                if policy_unchanged {
                    let (upstream, cooldown, limit_cooldown) = actix_cloud::tokio::join!(
                        cache.upstream_by_id(route.upstream_llm_id),
                        upstream_health::cooldown_until(memorydb, route.upstream_llm_id, now),
                        upstream_limit::cooldown_until(memorydb, route.upstream_llm_id, now),
                    );
                    if let Some(upstream) = upstream?
                        && conversion::supported(
                            upstream.endpoints_for(cached_model),
                            endpoint,
                            cached_upstream,
                            policy.conversion,
                        )
                        && cooldown.is_none()
                        && limit_cooldown.is_none()
                    {
                        if let Some(message) =
                            blocked_by_quota(memorydb, &sauron.db.conn, &upstream, now).await
                        {
                            cost_limited = Some(message);
                        } else {
                            return Ok(RouteOutcome::Route(vec![ResolvedRoute {
                                upstream,
                                conversion: Conversion {
                                    request: endpoint,
                                    upstream: cached_upstream,
                                },
                                model: route.upstream_model,
                                // Logs record the name the policy had when the session
                                // was routed, not its current name.
                                policy: Some((
                                    policy.id,
                                    route.router_policy_name.clone().unwrap_or_default(),
                                )),
                                policy_version: Some(version),
                            }]));
                        }
                    }
                }
            }
            if let Err(err) = session::delete(memorydb, endpoint, vkid, session_id).await {
                warn!(error = %err, "failed to drop stale gateway session route");
            }
        }
    }

    let mut policies = cache.snapshot(vkid).await?.unwrap_or_default();
    // Scheduler state is only needed when a policy asks for `optimize`, and
    // reading it scans the shared scheduler state.
    let scheduler_stats = if policies
        .iter()
        .any(|policy| references_optimize(&sauron.cel, policy))
    {
        Some(scheduler_state(sauron).await)
    } else {
        None
    };
    let loads = match &scheduler_stats {
        Some(stats) => scheduler_loads(stats, &cache).await,
        None => HashMap::new(),
    };
    let context = CelVariables {
        model,
        headers,
        loads,
    }
    .context(&sauron.cel)?;
    for policy in &mut policies {
        match condition_matches(&sauron.cel, policy, &context) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(err) => {
                record_policy_error(&sauron.db.conn, memorydb, policy, Some(err)).await;
                continue;
            }
        }
        let decision = match evaluate_policy(&sauron.cel, policy, &context) {
            Ok(decision) => decision,
            Err(err) => {
                record_policy_error(&sauron.db.conn, memorydb, policy, Some(err)).await;
                continue;
            }
        };
        match decision {
            PolicyDecision::Reject => return Ok(RouteOutcome::Reject),
            PolicyDecision::Continue => continue,
            PolicyDecision::Targets(targets) => {
                let version = session::policy_version(policy);
                let mut routes = Vec::new();
                let mut errors = Vec::new();
                for target in targets {
                    let Some(target) = parse_target(&target) else {
                        warn!(
                            policy = %policy.name,
                            target = %target,
                            "invalid router policy target"
                        );
                        errors.push(format!("invalid target: {target}"));
                        continue;
                    };
                    let Some(upstream) = cache.upstream_by_name(&target.upstream_name).await?
                    else {
                        // The enabled-only lookup hides disabled rows; fetch
                        // once more to tell a disabled upstream from a missing
                        // one and report a temporary outage instead of 404.
                        if let Some(upstream) =
                            cache.upstream_by_name_any(&target.upstream_name).await?
                            && !upstream.enable
                        {
                            let message = format!("upstream disabled: {}", upstream.name);
                            errors.push(message.clone());
                            unavailable.get_or_insert(message);
                        } else {
                            errors.push(format!("upstream not found: {}", target.upstream_name));
                        }
                        continue;
                    };
                    let upstream_model = target.model.as_deref().unwrap_or(model);
                    let Some(conversion) =
                        conversion::plan(upstream.endpoints_for(upstream_model), endpoint).filter(
                            |conversion| conversion::allows(policy.conversion, *conversion),
                        )
                    else {
                        errors.push(format!(
                            "upstream endpoint unsupported: {} ({})",
                            upstream.name,
                            endpoint.as_str()
                        ));
                        continue;
                    };
                    let (health_cooldown, limit_cooldown) = actix_cloud::tokio::join!(
                        upstream_health::cooldown_until(memorydb, upstream.id, now),
                        upstream_limit::cooldown_until(memorydb, upstream.id, now),
                    );
                    if let Some(until) = health_cooldown {
                        let message = format!(
                            "upstream cooling down: {} until {}",
                            upstream.name,
                            until.to_rfc3339()
                        );
                        errors.push(message.clone());
                        unavailable.get_or_insert(message);
                        continue;
                    }
                    if let Some(until) = limit_cooldown {
                        let message = format!(
                            "upstream quota cooling down: {} until {}",
                            upstream.name,
                            until.to_rfc3339()
                        );
                        errors.push(message.clone());
                        cost_limited = Some(message);
                        continue;
                    }
                    if let Some(message) =
                        blocked_by_quota(memorydb, &sauron.db.conn, &upstream, now).await
                    {
                        errors.push(message.clone());
                        cost_limited = Some(message);
                        continue;
                    }
                    routes.push(ResolvedRoute {
                        upstream,
                        conversion,
                        model: target.model,
                        policy: Some((policy.id, policy.name.clone())),
                        policy_version: Some(version.clone()),
                    });
                }
                // A load-ordered policy keeps its order once every native
                // candidate is saturated, so an idle converted candidate is
                // not pushed behind capacity-blocked natives.
                let load_ordered = orders_with_optimize(&sauron.cel, policy);
                let saturated = |route: &ResolvedRoute| {
                    load_ordered
                        && scheduler_stats.as_ref().is_some_and(|stats| {
                            stats
                                .get(&route.upstream.id)
                                .is_some_and(|load| load.saturated(route.upstream.max_concurrency))
                        })
                };
                conversion::order(
                    policy.conversion,
                    &mut routes,
                    |route| route.conversion,
                    saturated,
                );
                if routes.is_empty() {
                    if errors.is_empty() {
                        errors.push("no usable target".to_owned());
                    }
                    record_policy_error(&sauron.db.conn, memorydb, policy, Some(errors.join("; ")))
                        .await;
                    continue;
                }
                record_policy_error(&sauron.db.conn, memorydb, policy, None).await;
                return Ok(RouteOutcome::Route(routes));
            }
        }
    }
    if let Some(message) = cost_limited {
        return Ok(RouteOutcome::RateLimited(message));
    }
    if let Some(message) = unavailable {
        return Ok(RouteOutcome::TemporarilyUnavailable(message));
    }
    Ok(RouteOutcome::NotFound)
}

/// Live scheduler state per upstream. A failed read degrades to an empty
/// snapshot so routing treats upstreams as idle.
async fn scheduler_state(sauron: &Sauron) -> HashMap<HyUuid, SchedulerLoad> {
    match sauron.scheduler.stats().await {
        Ok(stats) => stats,
        Err(err) => {
            warn!(
                error = %err,
                "failed to read scheduler state, treating upstreams as idle"
            );
            HashMap::new()
        }
    }
}

/// Current `queued + in_flight` scheduler load per upstream name, for the
/// `optimize` CEL function. Only upstreams with a concurrency limit are
/// included: unlimited ones are never queued and keep counting as idle.
async fn scheduler_loads<C: sea_orm::ConnectionTrait>(
    stats: &HashMap<HyUuid, SchedulerLoad>,
    cache: &RouteCacheService<'_, C>,
) -> HashMap<String, i64> {
    // Idle upstreams are absent from the map and count as zero, so skip them
    // instead of resolving their names.
    let loads = join_all(
        stats
            .iter()
            .filter(|(_, load)| load.in_flight > 0 || load.queued > 0)
            .map(|(id, load)| {
                let (id, load) = (*id, *load);
                async move { (id, load, cache.upstream_by_id(id).await) }
            }),
    )
    .await;
    let mut by_name = HashMap::with_capacity(loads.len());
    for (id, load, upstream) in loads {
        match upstream {
            Ok(Some(upstream)) if upstream.max_concurrency > 0 => {
                by_name.insert(
                    upstream.name,
                    i64::from(load.in_flight) + i64::from(load.queued),
                );
            }
            Ok(Some(_)) | Ok(None) => {}
            Err(err) => {
                warn!(
                    upstream = %id,
                    error = %err,
                    "failed to resolve upstream name for scheduler load"
                );
            }
        }
    }
    by_name
}

/// Check whether `upstream` has exhausted a spending limit, caching the
/// resulting cooldown. Returns the rejection reason when blocked.
async fn blocked_by_quota(
    memorydb: &Arc<dyn MemoryDB>,
    db: &sea_orm::DatabaseConnection,
    upstream: &upstream_llms::Model,
    now: DateTime<Utc>,
) -> Option<String> {
    match billing::upstream_over_quota(db, upstream, now).await {
        Ok(Some(over)) => {
            if let Err(err) =
                upstream_limit::set_cooldown(memorydb, upstream.id, over.reset_at, "quota").await
            {
                warn!(
                    upstream = %upstream.name,
                    error = %err,
                    "failed to set upstream quota cooldown"
                );
            }
            Some(format!(
                "upstream quota exceeded: {} until {}",
                upstream.name,
                over.reset_at.to_rfc3339()
            ))
        }
        Ok(None) => None,
        Err(err) => {
            warn!(
                upstream = %upstream.name,
                error = %err,
                "failed to read upstream quota, allowing request"
            );
            None
        }
    }
}

/// Record the requested model of a request rejected before route resolution.
async fn record_routing_failure(
    sauron: &Sauron,
    global: &GlobalState,
    log: &RequestLogContext,
    endpoint: Endpoint,
    model: &str,
    stream: bool,
) {
    let data = QueuedLog {
        model: Some(model.to_owned()),
        request_endpoint: Some(endpoint.as_str().to_owned()),
        stream,
        parse_ms: log.parse_ms(),
        ..Default::default()
    };
    queue_log(sauron, global, log, data).await;
}

/// Mark `log` queued and persist `data`.
async fn queue_log(
    sauron: &Sauron,
    global: &GlobalState,
    log: &RequestLogContext,
    data: QueuedLog,
) {
    log.mark_queued();
    if let Err(err) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .mark_queued(log.id(), data, log.cache_ttl())
        .await
    {
        warn!(
            id = %log.id(),
            error = %err,
            "failed to mark gateway request log queued"
        );
    }
}

/// Record an upstream attempt: cache-only breaker state and `last_error`.
async fn record_upstream_attempt(
    db: &sea_orm::DatabaseConnection,
    memorydb: &Arc<dyn MemoryDB>,
    upstream: &mut upstream_llms::Model,
    attempt: UpstreamAttempt,
) {
    if let Err(err) = route_cache::record_upstream_attempt(db, memorydb, upstream, attempt).await {
        warn!(
            upstream = %upstream.name,
            error = %err,
            "failed to record upstream attempt"
        );
    }
}

/// Record or clear `policy`'s last error, refreshing its cache entry.
async fn record_policy_error(
    db: &sea_orm::DatabaseConnection,
    memorydb: &Arc<dyn MemoryDB>,
    policy: &mut router_policies::Model,
    error: Option<String>,
) {
    if let Err(err) = route_cache::set_policy_last_error(db, memorydb, policy, error).await {
        warn!(
            policy = %policy.name,
            error = %err,
            "failed to record router policy error"
        );
    }
}
