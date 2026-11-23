use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use actix_cloud::{
    actix_web::{
        Error, HttpMessage as _,
        body::MessageBody,
        dev::{ServiceRequest, ServiceResponse},
        error::ErrorInternalServerError,
        http::header,
        middleware::Next,
        rt::spawn,
        web::{Data, Query},
    },
    memorydb::MemoryDB,
    state::GlobalState,
    tracing::error,
};
use actix_cloud_extra::HyUuid;
use sea_orm::{ConnectionTrait, DatabaseConnection};

use crate::{
    api::{Request, Sauron},
    core::{
        entity::request_logs::RequestParams,
        gateway::session::extract_session_id,
        request_log::{
            CompletedLog, CreatedLog,
            service::{RequestLogService, RequestLogServiceError},
        },
    },
};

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
}

impl RequestLogContext {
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
        if self.completed.load(Ordering::Acquire) {
            return Ok(());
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
        if self.context.completed.load(Ordering::Acquire) {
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
    let context = create_log(&req, &sauron, &global, created_at).await?;
    let guard = context.as_ref().map(|context| {
        CompletionGuard::new(context, sauron.db.conn.clone(), global.memorydb.clone())
    });
    if let Some(context) = &context {
        req.extensions_mut().insert(context.clone());
    }

    let result = next.call(req).await;

    // Handlers that completed the log themselves leave the flag set; everyone
    // else is completed here.
    if let Some(context) = context {
        let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
        if let Err(err) = context
            .mark_completed(&service, CompletedLog::default())
            .await
        {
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

/// Create the request log for `req`, returning its context.
///
/// A logging failure is reported and yields `None`; the request continues.
async fn create_log(
    req: &ServiceRequest,
    sauron: &Sauron,
    global: &GlobalState,
    created_at: Instant,
) -> Result<Option<RequestLogContext>, Error> {
    let (vkid, vkname, client_ip) = {
        let extensions = req.extensions();
        let request = extensions
            .get::<Request>()
            .ok_or_else(|| ErrorInternalServerError("missing request context"))?;
        let vkid = request
            .token
            .vkid
            .ok_or_else(|| ErrorInternalServerError("missing virtual key"))?;
        (
            vkid,
            request.token.vkname.clone().unwrap_or_default(),
            request.extension.real_ip.ip().to_string(),
        )
    };
    let log = CreatedLog {
        parent_id: None,
        virtual_key_id: vkid,
        virtual_key_name: vkname,
        session_id: extract_session_id(req.headers()),
        method: req.method().as_str().to_owned(),
        path: req.path().to_owned(),
        request_params: query_params(req),
        client_ip: Some(client_ip),
        user_agent: req
            .headers()
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
    };
    match RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .mark_created(log)
        .await
    {
        Ok(model) => Ok(Some(RequestLogContext {
            id: model.id,
            stages: Arc::new(Mutex::new(StageTimes {
                created_at,
                queued_at: None,
                awaked_at: None,
                sent_at: None,
                outputting_at: None,
            })),
            completed: Arc::new(AtomicBool::new(false)),
        })),
        Err(err) => {
            error!(error = %err, "failed to create gateway request log");
            Ok(None)
        }
    }
}

/// Parse the request query string into a string key-value object.
fn query_params(req: &ServiceRequest) -> Option<RequestParams> {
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
    use std::sync::{Arc, atomic::AtomicBool};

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
        RequestLogContext {
            id: uid(1),
            stages: Arc::new(Mutex::new(StageTimes {
                created_at: Instant::now(),
                queued_at: None,
                awaked_at: None,
                sent_at: None,
                outputting_at: None,
            })),
            completed: Arc::new(AtomicBool::new(false)),
        }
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
