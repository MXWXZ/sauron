use std::{collections::HashMap, sync::Arc, time::Duration};

use actix_cloud::{
    actix_web::{
        HttpMessage as _, HttpRequest, HttpResponse,
        http::header,
        web::{Bytes, Data, ReqData},
    },
    memorydb::MemoryDB,
    response::RspResult,
    state::GlobalState,
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use serde::Deserialize;

use crate::{
    api::{Request, Sauron},
    core::{
        entity::upstream_llms::{self, Provider},
        gateway::{
            error::{AnthropicError, GatewayError, complete_error},
            logging::RequestLogContext,
            models::{ModelList, collect_models},
            policy::{
                CelVariables, PolicyDecision, condition_matches, evaluate_policy, parse_target,
            },
            session::{self, SessionRoute},
        },
        request_log::{QueuedLog, service::RequestLogService},
        route_cache::service::RouteCacheService,
        setting::{REQUEST_SESSION_TTL, service::SettingService},
    },
};

/// Handler of `GET /openai/models` and `GET /anthropic/models`.
///
/// Returns the deduplicated model schemas of the enabled router policies
/// authorized to the calling virtual key, in policy priority order.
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

/// Fields of an Anthropic Messages request needed by the handler.
#[derive(Deserialize)]
struct MessagesRequest {
    model: String,
    #[serde(default)]
    stream: bool,
}

/// Resolved upstream route of a gateway request.
struct ResolvedRoute {
    upstream: upstream_llms::Model,
    model: String,
    /// Router policy that produced the route; absent on a session cache hit.
    policy: Option<(HyUuid, String)>,
}

/// Result of resolving the route of a gateway request.
enum RouteOutcome {
    Route(Box<ResolvedRoute>),
    Reject,
    Unavailable,
}

/// Handler of `POST /anthropic/v1/messages`.
///
/// Parses the requested model, resolves the upstream route (session cache
/// first, then the router policies), records the queued request log and echoes
/// the request body until upstream proxying is implemented.
pub(crate) async fn anthropic_messages(
    req: HttpRequest,
    request: ReqData<Request>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
    body: Bytes,
) -> RspResult<HttpResponse> {
    let messages = match serde_json::from_slice::<MessagesRequest>(&body) {
        Ok(messages) => messages,
        Err(err) => {
            return Ok(complete_error(
                &AnthropicError,
                GatewayError::InvalidRequest(err.to_string()),
                &req,
                &request,
                &sauron,
                &global,
            )
            .await);
        }
    };
    if messages.model.is_empty() {
        return Ok(complete_error(
            &AnthropicError,
            GatewayError::InvalidRequest("model: must not be empty".to_owned()),
            &req,
            &request,
            &sauron,
            &global,
        )
        .await);
    }
    let vkid = request
        .token
        .vkid
        .ok_or_else(|| anyhow::anyhow!("missing virtual key"))?;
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
    let session_ttl = SettingService::new(&sauron.db.conn)
        .get_cached(&global.memorydb, &REQUEST_SESSION_TTL)
        .await?;
    let route = match resolve_route(
        &sauron,
        &global.memorydb,
        vkid,
        &messages.model,
        &headers,
        session_id.as_deref(),
        session_ttl,
    )
    .await?
    {
        RouteOutcome::Route(route) => *route,
        RouteOutcome::Reject => {
            return Ok(complete_error(
                &AnthropicError,
                GatewayError::ModelForbidden(messages.model.clone()),
                &req,
                &request,
                &sauron,
                &global,
            )
            .await);
        }
        RouteOutcome::Unavailable => {
            return Ok(complete_error(
                &AnthropicError,
                GatewayError::ModelNotFound(messages.model.clone()),
                &req,
                &request,
                &sauron,
                &global,
            )
            .await);
        }
    };

    let log = req.extensions().get::<RequestLogContext>().cloned();
    if let Some(log) = log {
        let parse_ms = i32::try_from(log.created_at().elapsed().as_millis()).ok();
        let data = QueuedLog {
            model: Some(messages.model.clone()),
            upstream_model: Some(route.model.clone()),
            provider: Some(route.upstream.provider.as_str().to_owned()),
            router_policy_id: route.policy.as_ref().map(|(id, _)| *id),
            router_policy_name: route.policy.as_ref().map(|(_, name)| name.clone()),
            upstream_llm_id: Some(route.upstream.id),
            upstream_llm_name: Some(route.upstream.name.clone()),
            stream: messages.stream,
            parse_ms,
        };
        if let Err(err) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
            .mark_queued(log.id(), data)
            .await
        {
            warn!(
                id = %log.id(),
                error = %err,
                "failed to mark gateway request log queued"
            );
        } else {
            log.mark_queued();
        }
    }

    Ok(respond(body, messages.stream))
}

/// Resolve the Anthropic upstream route for `model`.
///
/// The session route cache is consulted first when `session_id` is present.
/// On a hit the cached route is reused and its TTL refreshed; a stale route
/// (deleted upstream, disabled or non-Anthropic provider) is dropped and the
/// router policies are evaluated instead. Policies are evaluated in priority
/// order: `reject` stops the request, `continue` falls through, and the first
/// resolvable target is cached in the session when possible.
async fn resolve_route(
    sauron: &Sauron,
    memorydb: &Arc<dyn MemoryDB>,
    vkid: HyUuid,
    model: &str,
    headers: &HashMap<String, String>,
    session_id: Option<&str>,
    session_ttl: Duration,
) -> RspResult<RouteOutcome> {
    let cache = RouteCacheService::new(&sauron.db.conn, memorydb.clone(), &sauron.cel);
    if let Some(session_id) = session_id
        && let Some(route) =
            session::get(memorydb, vkid, Provider::Anthropic, session_id, session_ttl).await?
    {
        match cache.upstream_by_id(route.upstream_llm_id).await? {
            Some(upstream) if upstream.provider == Provider::Anthropic => {
                return Ok(RouteOutcome::Route(Box::new(ResolvedRoute {
                    upstream,
                    model: route.upstream_model,
                    policy: None,
                })));
            }
            _ => {
                if let Err(err) =
                    session::delete(memorydb, vkid, Provider::Anthropic, session_id).await
                {
                    warn!(error = %err, "failed to drop stale gateway session route");
                }
            }
        }
    }

    let policies = cache.snapshot(vkid).await?.unwrap_or_default();
    let context = CelVariables { model, headers }.context(&sauron.cel)?;
    for policy in &policies {
        if !condition_matches(&sauron.cel, policy, &context) {
            continue;
        }
        match evaluate_policy(&sauron.cel, policy, &context) {
            PolicyDecision::Reject => return Ok(RouteOutcome::Reject),
            PolicyDecision::Continue => continue,
            PolicyDecision::Targets(targets) => {
                for target in targets {
                    let Some(target) = parse_target(&target) else {
                        warn!(
                            policy = %policy.name,
                            target = %target,
                            "invalid router policy target"
                        );
                        continue;
                    };
                    let Some(upstream) = cache.upstream_by_name(&target.upstream_name).await?
                    else {
                        continue;
                    };
                    if upstream.provider != Provider::Anthropic {
                        continue;
                    }
                    if let Some(session_id) = session_id {
                        let route = SessionRoute {
                            upstream_llm_id: upstream.id,
                            upstream_llm_name: upstream.name.clone(),
                            upstream_model: target.model.clone(),
                        };
                        if let Err(err) = session::set(
                            memorydb,
                            vkid,
                            Provider::Anthropic,
                            session_id,
                            &route,
                            session_ttl,
                        )
                        .await
                        {
                            warn!(error = %err, "failed to cache gateway session route");
                        }
                    }
                    return Ok(RouteOutcome::Route(Box::new(ResolvedRoute {
                        upstream,
                        model: target.model,
                        policy: Some((policy.id, policy.name.clone())),
                    })));
                }
            }
        }
    }
    Ok(RouteOutcome::Unavailable)
}

/// Build the echo response shared by streaming and non-streaming requests.
///
/// Only the content type and cache header differ.
fn respond(body: Bytes, stream: bool) -> HttpResponse {
    let mut response = HttpResponse::Ok();
    if stream {
        response
            .content_type("text/event-stream")
            .insert_header((header::CACHE_CONTROL, "no-cache"));
    } else {
        response.content_type("application/json");
    }
    response.body(body)
}
