use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use actix_cloud::{
    actix_web::{
        Error, HttpMessage as _, HttpRequest,
        body::MessageBody,
        dev::{ServiceRequest, ServiceResponse},
        error::ErrorInternalServerError,
        http::{Method, header},
        middleware::Next,
        rt::spawn,
        web::{Bytes, Data, Query},
    },
    memorydb::MemoryDB,
    state::GlobalState,
    tracing::{error, warn},
};
use actix_cloud_extra::HyUuid;
use nazgul::Loss;
use sea_orm::{ConnectionTrait, DatabaseConnection};

use crate::{
    api::{KeepErrorBody, Request, Sauron},
    core::{
        conversion,
        entity::request_logs::RequestParams,
        gateway::session::extract_session_id,
        request_log::{
            CompletedLog, CreatedLog, DEFAULT_CACHE_TTL,
            body::{BodyLogConfig, BodyLogHandle, spawn_body_log},
            service::{RequestLogService, RequestLogServiceError},
        },
        setting::{CACHE_MAX_REQUEST_BODY_BUFFER, REQUEST_LOG_DATA, service::SettingService},
    },
};

/// Positive seconds as a [`Duration`]; non-positive or out-of-range values
/// clamp to one second.
fn positive_secs(seconds: i32) -> Duration {
    Duration::from_secs(u64::try_from(seconds).unwrap_or(1).max(1))
}

/// Stage timestamps collected while a gateway request is in flight.
#[derive(Clone, Copy)]
pub(crate) struct StageTimes {
    pub created_at: Instant,
    pub queued_at: Option<Instant>,
    pub awaked_at: Option<Instant>,
    pub sent_at: Option<Instant>,
    pub outputting_at: Option<Instant>,
}

/// Request-log handle inserted by [`log_request`] for gateway handlers.
///
/// Handlers complete the log themselves through
/// [`RequestLogContext::mark_completed`] when they control the end of the
/// request; otherwise the middleware completes it once the handler returns.
#[derive(Clone)]
pub(crate) struct RequestLogContext {
    id: HyUuid,
    stages: Arc<Mutex<StageTimes>>,
    completed: Arc<AtomicBool>,
    deferred: Arc<AtomicBool>,
    body: Option<BodyLogHandle>,
    cache_ttl: Arc<Mutex<Duration>>,
    /// Conversion losses accumulated for this attempt.
    losses: Arc<Mutex<Vec<Loss>>>,
}

impl RequestLogContext {
    /// Create the context of request log `id`, entered at `created_at`.
    fn new(id: HyUuid, created_at: Instant) -> Self {
        Self {
            id,
            stages: Arc::new(Mutex::new(StageTimes {
                created_at,
                queued_at: None,
                awaked_at: None,
                sent_at: None,
                outputting_at: None,
            })),
            completed: Arc::new(AtomicBool::new(false)),
            deferred: Arc::new(AtomicBool::new(false)),
            body: None,
            cache_ttl: Arc::new(Mutex::new(DEFAULT_CACHE_TTL)),
            losses: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Attach a body writer to this context.
    fn with_body(mut self, body: BodyLogHandle) -> Self {
        self.body = Some(body);
        self
    }

    /// Body logging configuration, inherited by retry logs.
    pub(crate) fn body_config(&self) -> Option<BodyLogConfig> {
        self.body.as_ref().map(BodyLogHandle::config)
    }

    /// Body writer, if body logging is enabled.
    pub(crate) fn body_handle(&self) -> Option<BodyLogHandle> {
        self.body.clone()
    }

    /// Append the client request body and mark its end.
    pub(crate) async fn body_request(&self, body: &Bytes) {
        if let Some(body_log) = &self.body {
            body_log.request(body).await;
            body_log.request_end().await;
        }
    }

    /// Set the body cache TTL, normally to the resolved upstream timeout.
    pub(crate) async fn body_set_ttl(&self, seconds: i32) {
        if let Some(body_log) = &self.body {
            body_log.set_ttl(positive_secs(seconds)).await;
        }
    }

    /// Cache lifetime of in-flight request log updates.
    pub(crate) fn cache_ttl(&self) -> Duration {
        *self
            .cache_ttl
            .lock()
            .expect("request log cache ttl poisoned")
    }

    /// Set the cache lifetime, normally to the resolved upstream timeout.
    pub(crate) fn set_cache_ttl(&self, seconds: i32) {
        *self
            .cache_ttl
            .lock()
            .expect("request log cache ttl poisoned") = positive_secs(seconds);
    }

    /// Append a response body chunk.
    pub(crate) async fn body_response(&self, body: &Bytes) {
        if let Some(body_log) = &self.body {
            body_log.response(body).await;
        }
    }

    /// Flush the body writer. Idempotent.
    pub(crate) async fn body_finish(&self) {
        if let Some(body_log) = &self.body {
            body_log.finish().await;
        }
    }

    /// Append conversion losses collected for this attempt.
    pub(crate) fn add_losses(&self, losses: impl IntoIterator<Item = Loss>) {
        self.losses
            .lock()
            .expect("request log losses poisoned")
            .extend(losses);
    }

    /// Conversion losses collected for this attempt.
    fn losses(&self) -> Vec<Loss> {
        self.losses
            .lock()
            .expect("request log losses poisoned")
            .clone()
    }

    /// Id of the request log.
    pub(crate) fn id(&self) -> HyUuid {
        self.id
    }

    /// Time the request entered the logging middleware.
    pub(crate) fn created_at(&self) -> Instant {
        self.stages().created_at
    }

    /// Stage timestamps recorded so far.
    pub(crate) fn stages(&self) -> StageTimes {
        *self
            .stages
            .lock()
            .expect("request log stage times poisoned")
    }

    /// Record the time the request log was queued, keeping the first value.
    pub(crate) fn mark_queued(&self) {
        self.mark(|stages| &mut stages.queued_at);
    }

    /// Record the time the request log was awaked, keeping the first value.
    pub(crate) fn mark_awaked(&self) {
        self.mark(|stages| &mut stages.awaked_at);
    }

    /// Record the time the request log was sent, keeping the first value.
    pub(crate) fn mark_sent(&self) {
        self.mark(|stages| &mut stages.sent_at);
    }

    /// Record the time the request log started outputting, keeping the first
    /// value.
    pub(crate) fn mark_outputting(&self) {
        self.mark(|stages| &mut stages.outputting_at);
    }

    fn mark(&self, select: impl FnOnce(&mut StageTimes) -> &mut Option<Instant>) {
        select(
            &mut self
                .stages
                .lock()
                .expect("request log stage times poisoned"),
        )
        .get_or_insert_with(Instant::now);
    }

    /// Whether the log was completed.
    fn completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }

    /// Defer completion until a streaming response body ends.
    ///
    /// The middleware skips its own completion for a deferred log; whoever
    /// streams the body must complete it.
    pub(crate) fn defer_completion(&self) {
        self.deferred.store(true, Ordering::Release);
    }

    /// Whether completion was deferred to the response body.
    pub(crate) fn deferred(&self) -> bool {
        self.deferred.load(Ordering::Acquire)
    }

    /// Milliseconds from `from` to now.
    fn stage_ms(from: Option<Instant>) -> Option<i32> {
        from.and_then(|at| i32::try_from(at.elapsed().as_millis()).ok())
    }

    /// Milliseconds since the context was created.
    pub(crate) fn parse_ms(&self) -> Option<i32> {
        Self::stage_ms(Some(self.created_at()))
    }

    /// Milliseconds since the request was queued.
    pub(crate) fn queue_ms(&self) -> Option<i32> {
        Self::stage_ms(self.stages().queued_at)
    }

    /// Milliseconds since the request was awoken.
    pub(crate) fn send_ms(&self) -> Option<i32> {
        Self::stage_ms(self.stages().awaked_at)
    }

    /// Milliseconds since the request was sent.
    pub(crate) fn ttft_ms(&self) -> Option<i32> {
        Self::stage_ms(self.stages().sent_at)
    }

    /// Milliseconds since outputting started.
    pub(crate) fn output_ms(&self) -> Option<i32> {
        Self::stage_ms(self.stages().outputting_at)
    }

    /// Milliseconds since the last recorded stage; for a failed request this
    /// covers waiting for the response or its body.
    pub(crate) fn failure_ms(&self) -> Option<i32> {
        let stages = self.stages();
        Self::stage_ms(stages.outputting_at.or(stages.sent_at))
    }

    /// Complete the request log unless it was already completed.
    ///
    /// The completion flag is set only after the service succeeds, so a failed
    /// handler-side completion can still be retried by the middleware.
    pub(crate) async fn mark_completed<C>(
        &self,
        service: &RequestLogService<'_, C>,
        data: CompletedLog,
    ) -> Result<(), RequestLogServiceError>
    where
        C: ConnectionTrait,
    {
        self.body_finish().await;
        if self.completed() {
            return Ok(());
        }
        let mut data = data;
        if data.losses.is_none() {
            data.losses = conversion::loss_payload(self.losses());
        }
        service.mark_completed(self.id, data).await?;
        self.completed.store(true, Ordering::Release);
        Ok(())
    }
}

/// Best-effort completion guard for the logging middleware.
///
/// If the middleware future is dropped before the log is completed (for
/// example when the HTTP/1 dispatcher drops the service future on a connection
/// error), the guard spawns a completion task. It cannot run after the process
/// exits, nor complete a handler that never returns.
struct CompletionGuard {
    context: RequestLogContext,
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
}

impl CompletionGuard {
    fn new(
        context: &RequestLogContext,
        db: DatabaseConnection,
        memorydb: Arc<dyn MemoryDB>,
    ) -> Self {
        Self {
            context: context.clone(),
            db,
            memorydb,
        }
    }
}

impl Drop for CompletionGuard {
    fn drop(&mut self) {
        if self.context.completed() || self.context.deferred() {
            return;
        }
        let context = self.context.clone();
        let db = self.db.clone();
        let memorydb = self.memorydb.clone();
        drop(spawn(async move {
            let service = RequestLogService::new(&db, memorydb);
            if let Err(err) = context
                .mark_completed(&service, CompletedLog::default())
                .await
            {
                error!(
                    id = %context.id(),
                    error = %err,
                    "failed to complete gateway request log"
                );
            }
        }));
    }
}

/// Read the body logging configuration for this request.
///
/// Only gateway POST requests are captured.
/// Settings failures only disable body logging; they never fail the request.
async fn body_logging_config(
    req: &ServiceRequest,
    sauron: &Sauron,
    global: &GlobalState,
) -> Option<BodyLogConfig> {
    if req.method() != Method::POST {
        return None;
    }
    let service = SettingService::new(&sauron.db.conn);
    let enabled = match service
        .get_cached(&global.memorydb, &REQUEST_LOG_DATA)
        .await
    {
        Ok(enabled) => enabled,
        Err(err) => {
            warn!(error = %err, "failed to read request.log_data, disabling body logging");
            return None;
        }
    };
    if !enabled {
        return None;
    }
    match service
        .get_cached(&global.memorydb, &CACHE_MAX_REQUEST_BODY_BUFFER)
        .await
    {
        Ok(bytes) => Some(BodyLogConfig::from_bytes(bytes)),
        Err(err) => {
            warn!(
                error = %err,
                "failed to read cache.max_request_body_buffer, disabling body logging"
            );
            None
        }
    }
}

/// Middleware recording every gateway request in `request_logs`.
///
/// Wrapped with `middleware::from_fn` on each gateway route, inside the auth
/// guard, so the [`Request`] extension is already populated when the log entry
/// is created. A missing prerequisite returns 500; a failed log write only skips
/// logging and never affects the request itself.
pub(crate) async fn log_request<B>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<B>, Error>
where
    B: MessageBody,
{
    let sauron = req
        .app_data::<Data<Sauron>>()
        .cloned()
        .ok_or_else(|| ErrorInternalServerError("missing sauron state"))?;
    let global = req
        .app_data::<Data<GlobalState>>()
        .cloned()
        .ok_or_else(|| ErrorInternalServerError("missing global state"))?;

    let created_at = Instant::now();
    let body_config = body_logging_config(&req, &sauron, &global).await;
    let context = create_log(&req, &sauron, &global, created_at, body_config).await?;
    let guard = context.as_ref().map(|context| {
        CompletionGuard::new(context, sauron.db.conn.clone(), global.memorydb.clone())
    });
    if let Some(context) = &context {
        req.extensions_mut().insert(context.clone());
    }

    let mut result = next.call(req).await;
    if let Ok(rsp) = &mut result {
        rsp.response_mut().extensions_mut().insert(KeepErrorBody);
    }

    // Handlers that completed the log themselves leave the flag set; handlers
    // that stream the response body complete it when the body ends.
    if let Some(context) = context
        && !context.deferred()
    {
        let data = match &result {
            Ok(rsp) => CompletedLog {
                status_code: Some(i32::from(rsp.status().as_u16())),
                ..Default::default()
            },
            Err(err) => {
                let status = err.as_response_error().status_code();
                CompletedLog {
                    status_code: Some(i32::from(status.as_u16())),
                    error: Some(err.to_string()),
                    output_ms: context.failure_ms(),
                    ..Default::default()
                }
            }
        };
        let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
        if let Err(err) = context.mark_completed(&service, data).await {
            error!(
                id = %context.id(),
                elapsed_ms = context.created_at().elapsed().as_millis(),
                error = %err,
                "failed to complete gateway request log"
            );
        }
    }
    drop(guard);
    result
}

/// Build the request log of `req`, chained to `parent_id`.
fn created_log(req: &HttpRequest, request: &Request, parent_id: Option<HyUuid>) -> CreatedLog {
    CreatedLog {
        parent_id,
        virtual_key_id: request.token.vkid.unwrap(),
        virtual_key_name: request.token.vkname.clone().unwrap_or_default(),
        session_id: extract_session_id(req.headers()),
        method: req.method().as_str().to_owned(),
        path: req.path().to_owned(),
        request_params: query_params(req),
        client_ip: Some(request.extension.real_ip.ip().to_string()),
        user_agent: req
            .headers()
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
    }
}

/// Create `log` and return its in-flight context.
async fn insert_log(
    sauron: &Sauron,
    global: &GlobalState,
    log: CreatedLog,
    created_at: Instant,
    body_config: Option<BodyLogConfig>,
) -> Option<RequestLogContext> {
    let parent_id = log.parent_id;
    let persist = body_config.is_some();
    let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
    let (model, persisted) = match service.mark_created_with(log, persist).await {
        Ok(value) => value,
        Err(err) => {
            error!(
                parent_id = ?parent_id,
                error = %err,
                "failed to create gateway request log"
            );
            return None;
        }
    };

    let context = RequestLogContext::new(model.id, created_at);
    let Some(config) = body_config.filter(|_| persisted) else {
        return Some(context);
    };
    let body = spawn_body_log(
        sauron.db.conn.clone(),
        global.memorydb.clone(),
        model.id,
        config,
    );
    Some(context.with_body(body))
}

/// Create the request log for `req`, returning its context.
///
/// A logging failure is reported and yields `None`; the request continues.
async fn create_log(
    req: &ServiceRequest,
    sauron: &Sauron,
    global: &GlobalState,
    created_at: Instant,
    body_config: Option<BodyLogConfig>,
) -> Result<Option<RequestLogContext>, Error> {
    let log = {
        let extensions = req.extensions();
        let request = extensions
            .get::<Request>()
            .ok_or_else(|| ErrorInternalServerError("missing request context"))?;
        created_log(req.request(), request, None)
    };
    Ok(insert_log(sauron, global, log, created_at, body_config).await)
}

/// Create the request log of a retry attempt chained to `parent_id`.
///
/// A logging failure is reported and yields `None`; the caller decides
/// whether to retry without a log.
pub(super) async fn create_retry_log(
    req: &HttpRequest,
    request: &Request,
    sauron: &Sauron,
    global: &GlobalState,
    parent_id: HyUuid,
    body_config: Option<BodyLogConfig>,
) -> Option<RequestLogContext> {
    let log = created_log(req, request, Some(parent_id));
    insert_log(sauron, global, log, Instant::now(), body_config).await
}

/// Parse the request query string into a string key-value object.
fn query_params(req: &HttpRequest) -> Option<RequestParams> {
    let query = req.query_string();
    if query.is_empty() {
        return None;
    }
    Query::<RequestParams>::from_query(query)
        .ok()
        .map(|params| params.into_inner())
        .filter(|params| !params.0.is_empty())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use actix_cloud::{
        chrono::Utc,
        memorydb::{MemoryDB, default::DefaultBackend},
        tokio,
    };
    use sea_orm::{DbBackend, DbErr, MockDatabase};

    use super::*;
    use crate::core::{entity::request_logs, request_log::test_support::uid};

    fn model(id: HyUuid) -> request_logs::Model {
        request_logs::Model {
            id,
            virtual_key_id: uid(9_999),
            virtual_key_name: "vk".into(),
            method: "POST".into(),
            path: "/v1/messages".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            ..Default::default()
        }
    }

    fn context() -> RequestLogContext {
        RequestLogContext::new(uid(1), Instant::now())
    }

    #[test]
    fn stage_times_keep_the_first_value() {
        let context = context();
        assert!(context.stages().queued_at.is_none());
        context.mark_queued();
        let queued_at = context.stages().queued_at;
        context.mark_queued();
        assert_eq!(context.stages().queued_at, queued_at);

        context.mark_awaked();
        context.mark_sent();
        context.mark_outputting();
        let stages = context.stages();
        assert!(stages.awaked_at.is_some());
        assert!(stages.sent_at.is_some());
        assert!(stages.outputting_at.is_some());
    }

    #[actix_cloud::tokio::test]
    async fn mark_completed_runs_only_once() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(uid(1))]])
            .into_connection();
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new());
        let service = RequestLogService::new(&db, memorydb);
        let context = context();

        context
            .mark_completed(&service, CompletedLog::default())
            .await
            .unwrap();
        context
            .mark_completed(&service, CompletedLog::default())
            .await
            .unwrap();

        assert_eq!(db.clone().into_transaction_log().len(), 1);
    }

    #[actix_cloud::tokio::test]
    async fn failed_mark_completed_can_be_retried() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .append_query_results([vec![model(uid(1))]])
            .into_connection();
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new());
        let service = RequestLogService::new(&db, memorydb);
        let context = context();

        assert!(
            context
                .mark_completed(&service, CompletedLog::default())
                .await
                .is_err()
        );
        context
            .mark_completed(&service, CompletedLog::default())
            .await
            .unwrap();

        assert_eq!(db.clone().into_transaction_log().len(), 2);
    }
}
