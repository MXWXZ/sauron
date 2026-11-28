use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use actix_cloud::{
    chrono::{DateTime, Utc},
    memorydb::MemoryDB,
    tokio,
    tracing::warn,
};
use actix_cloud_extra::{HyUuid, api::PaginationParam};
use anyhow::Result;
use sea_orm::{ActiveValue::Set, prelude::*};

use crate::core::{
    entity::request_logs,
    request_log::{
        AwakedLog, CompletedLog, CreatedLog, DEFAULT_CACHE_TTL, OutputtingLog, QueuedLog,
        RequestLogDetailRespData, RequestLogListChain, RequestLogListQuery, RequestLogListRespData,
        RequestLogSort, SentLog,
        body::{BodyKind, RequestLogBodyRepo},
        repo::RequestLogRepo,
    },
    truncate_chars,
};

#[derive(Debug, thiserror::Error)]
pub enum RequestLogServiceError {
    #[error("request log not found")]
    NotFound,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// How a transition is persisted.
#[derive(Clone, Copy)]
enum Persist {
    /// Write back to the cache with this TTL; the log stays in flight.
    Cache(Duration),
    /// Persist to the database and drop the cached copy.
    Final,
}

pub struct RequestLogService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
    memorydb: Arc<dyn MemoryDB>,
}

impl<'a, C> RequestLogService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C, memorydb: Arc<dyn MemoryDB>) -> Self {
        Self { db, memorydb }
    }

    /// Create a request log in the cache with the `created` status.
    #[cfg(test)]
    pub async fn mark_created(
        &self,
        log: CreatedLog,
    ) -> Result<request_logs::Model, RequestLogServiceError> {
        self.mark_created_with(log, false)
            .await
            .map(|(model, _)| model)
    }

    /// Create a request log, preferring the database when `persist` is set
    /// (body logging needs the row before body rows can reference it). Returns
    /// the model and whether it is in the database.
    pub async fn mark_created_with(
        &self,
        log: CreatedLog,
        persist: bool,
    ) -> Result<(request_logs::Model, bool), RequestLogServiceError> {
        let model = new_model(log, Utc::now());
        if persist {
            match RequestLogRepo::insert(self.db, &model).await {
                Ok(()) => return Ok((model, true)),
                Err(err) => {
                    warn!(
                        id = %model.id,
                        error = %err,
                        "failed to persist request log, falling back to cache"
                    );
                }
            }
        }
        match RequestLogRepo::cache_set_ex(&self.memorydb, &model, &DEFAULT_CACHE_TTL).await {
            Ok(()) => Ok((model, false)),
            Err(err) => {
                warn!(
                    id = %model.id,
                    error = %err,
                    "failed to cache new request log, falling back to database"
                );
                // Make later transitions take the database path even when the
                // cache write partially succeeded.
                let _ = RequestLogRepo::cache_delete(&self.memorydb, model.id).await;
                RequestLogRepo::insert(self.db, &model).await?;
                Ok((model, true))
            }
        }
    }

    /// Mark request log `id` as queued, recording the routing decision.
    /// `ttl` is normally the routed upstream's total timeout.
    pub async fn mark_queued(
        &self,
        id: HyUuid,
        mut data: QueuedLog,
        ttl: Duration,
    ) -> Result<(), RequestLogServiceError> {
        data.model = data
            .model
            .map(|value| truncate_chars(&value, MODEL_MAX_LEN));
        // The routed model id comes from a policy target and is not length
        // validated, so it still needs truncating.
        data.upstream_model = data
            .upstream_model
            .map(|value| truncate_chars(&value, MODEL_MAX_LEN));
        self.update_log(id, data, Persist::Cache(ttl)).await
    }

    pub async fn mark_awaked(
        &self,
        id: HyUuid,
        data: AwakedLog,
        ttl: Duration,
    ) -> Result<(), RequestLogServiceError> {
        self.update_log(id, data, Persist::Cache(ttl)).await
    }

    pub async fn mark_sent(
        &self,
        id: HyUuid,
        data: SentLog,
        ttl: Duration,
    ) -> Result<(), RequestLogServiceError> {
        self.update_log(id, data, Persist::Cache(ttl)).await
    }

    pub async fn mark_outputting(
        &self,
        id: HyUuid,
        data: OutputtingLog,
        ttl: Duration,
    ) -> Result<(), RequestLogServiceError> {
        self.update_log(id, data, Persist::Cache(ttl)).await
    }

    /// Mark request log `id` as completed and persist it.
    pub async fn mark_completed(
        &self,
        id: HyUuid,
        mut data: CompletedLog,
    ) -> Result<(), RequestLogServiceError> {
        data.stop_reason = data
            .stop_reason
            .map(|value| truncate_chars(&value, STOP_REASON_MAX_LEN));
        self.update_log(id, data, Persist::Final).await
    }

    /// Apply `update` to request log `id`, cache first with a database
    /// fallback; both stores receive identical fields.
    async fn update_log<U>(
        &self,
        id: HyUuid,
        update: U,
        persist: Persist,
    ) -> Result<(), RequestLogServiceError>
    where
        U: LogUpdate,
    {
        let result = match self.cached_log(id).await {
            Some(mut log) => {
                update.apply(&mut log);
                log.status = update.status();
                log.updated_at = Utc::now();
                match persist {
                    Persist::Cache(ttl) => {
                        if let Err(err) =
                            RequestLogRepo::cache_set_ex(&self.memorydb, &log, &ttl).await
                        {
                            warn!(
                                id = %id,
                                error = %err,
                                "failed to update cached request log, falling back to database"
                            );
                            let result = RequestLogRepo::upsert(self.db, &log, update.columns())
                                .await
                                .map_err(RequestLogServiceError::from);
                            let _ = RequestLogRepo::cache_delete(&self.memorydb, id).await;
                            result
                        } else {
                            Ok(())
                        }
                    }
                    Persist::Final => RequestLogRepo::upsert(self.db, &log, update.columns())
                        .await
                        .map_err(RequestLogServiceError::from),
                }
            }
            None => self.update_active_database(update.active_model(id)).await,
        };
        if matches!(persist, Persist::Final)
            && let Err(err) = RequestLogRepo::cache_delete(&self.memorydb, id).await
        {
            warn!(
                id = %id,
                error = %err,
                "failed to drop completed request log from cache"
            );
        }
        result
    }

    /// Load a request log from the cache, treating read failures as misses.
    async fn cached_log(&self, id: HyUuid) -> Option<request_logs::Model> {
        match RequestLogRepo::cache_get(&self.memorydb, id).await {
            Ok(log) => log,
            Err(err) => {
                warn!(
                    id = %id,
                    error = %err,
                    "request log cache read failed, falling back to database"
                );
                None
            }
        }
    }

    /// Update the fields set on `active`, or report that the log is unknown.
    async fn update_active_database(
        &self,
        active: request_logs::ActiveModel,
    ) -> Result<(), RequestLogServiceError> {
        if RequestLogRepo::update_active(self.db, active).await? {
            Ok(())
        } else {
            Err(RequestLogServiceError::NotFound)
        }
    }

    /// List root request logs newest first by default, together with their
    /// retry chains. Filters apply to roots; a cache failure degrades to the
    /// persisted logs only.
    pub async fn list(
        &self,
        page: PaginationParam,
        filter: RequestLogListQuery,
    ) -> Result<(Vec<RequestLogListChain>, u64), RequestLogServiceError> {
        let filter = filter.normalized();
        let cached = self.cached_models().await?;
        let (mut cached_roots, cached_children): (Vec<_>, Vec<_>) = cached
            .into_iter()
            .partition(|model| model.parent_id.is_none());
        cached_roots.retain(|log| filter.matches(log));

        let (roots, total) = self.root_page(&page, cached_roots, &filter).await?;
        let mut chains = self.descendants(&roots, cached_children).await?;
        Ok((
            roots
                .into_iter()
                .map(|root| RequestLogListChain {
                    chain: chains
                        .remove(&root.id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(RequestLogListRespData::from)
                        .collect(),
                    log: root.into(),
                })
                .collect(),
            total,
        ))
    }

    /// Return one request log with its captured bodies. The request body is
    /// read from the root of the retry chain; in-flight bodies merge the
    /// unflushed cache tail.
    pub async fn detail(
        &self,
        id: HyUuid,
    ) -> Result<Option<RequestLogDetailRespData>, RequestLogServiceError> {
        let Some((log, persisted)) = self.find_log(id).await? else {
            return Ok(None);
        };

        // The request body belongs to the root of the retry chain; response
        // bodies stay with the log that produced them.
        let (request_id, request_persisted, request_status) = if log.parent_id.is_some() {
            self.root_log(&log, persisted)
                .await?
                .unwrap_or((log.id, persisted, log.status))
        } else {
            (log.id, persisted, log.status)
        };
        let body = if persisted {
            RequestLogBodyRepo::find(self.db, log.id).await?
        } else {
            None
        };
        let mut request_body = if request_id == log.id {
            body.as_ref().and_then(|body| body.request_body.clone())
        } else if request_persisted {
            RequestLogBodyRepo::find(self.db, request_id)
                .await?
                .and_then(|body| body.request_body)
        } else {
            None
        };
        let mut response_body = body.and_then(|body| body.response_body);

        let request_cached = async {
            if request_persisted && request_status != request_logs::Status::Completed {
                RequestLogBodyRepo::cached_body(&self.memorydb, request_id, BodyKind::Request).await
            } else {
                None
            }
        };
        let response_cached = async {
            if persisted && log.status != request_logs::Status::Completed {
                RequestLogBodyRepo::cached_body(&self.memorydb, log.id, BodyKind::Response).await
            } else {
                None
            }
        };
        let (request_cached, response_cached) = tokio::join!(request_cached, response_cached);
        request_body = merge_body(request_body, request_cached);
        response_body = merge_body(response_body, response_cached);
        let output_tps = log.output_tps();
        Ok(Some(RequestLogDetailRespData {
            log,
            output_tps,
            request_body,
            response_body,
        }))
    }

    /// Find request log `id` in the database, falling back to the cache;
    /// returns the model and whether it came from the database.
    async fn find_log(
        &self,
        id: HyUuid,
    ) -> Result<Option<(request_logs::Model, bool)>, RequestLogServiceError> {
        match RequestLogRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
        {
            Some(log) => Ok(Some((log, true))),
            None => Ok(self.cached_log(id).await.map(|log| (log, false))),
        }
    }

    /// Return the root log's id, persistence and status, following
    /// `parent_id`; missing parents and cycles return `None`.
    async fn root_log(
        &self,
        log: &request_logs::Model,
        persisted: bool,
    ) -> Result<Option<(HyUuid, bool, request_logs::Status)>, RequestLogServiceError> {
        let mut id = log.id;
        let mut persisted = persisted;
        let mut status = log.status;
        let mut next = log.parent_id;
        let mut seen = HashSet::from([log.id]);
        while let Some(parent_id) = next {
            if !seen.insert(parent_id) {
                warn!(
                    id = %log.id,
                    parent = %parent_id,
                    "request log parent chain contains a cycle"
                );
                return Ok(None);
            }
            let Some((parent, parent_persisted)) = self.find_log(parent_id).await? else {
                warn!(
                    id = %log.id,
                    parent = %parent_id,
                    "request log parent is missing"
                );
                return Ok(None);
            };
            id = parent.id;
            persisted = parent_persisted;
            status = parent.status;
            next = parent.parent_id;
        }
        Ok(Some((id, persisted, status)))
    }

    /// Load cached logs that are not persisted yet; the database copy wins.
    async fn cached_models(&self) -> Result<Vec<request_logs::Model>, RequestLogServiceError> {
        let cached = match RequestLogRepo::cache_list(&self.memorydb).await {
            Ok(cached) => cached,
            Err(err) => {
                warn!(
                    error = %err,
                    "request log cache unavailable, listing database only"
                );
                return Ok(Vec::new());
            }
        };
        if cached.is_empty() {
            return Ok(cached);
        }
        let ids: Vec<HyUuid> = cached.iter().map(|model| model.id).collect();
        let persisted: HashSet<HyUuid> = RequestLogRepo::find_ids(self.db, &ids)
            .await?
            .into_iter()
            .collect();
        Ok(cached
            .into_iter()
            .filter(|model| !persisted.contains(&model.id))
            .collect())
    }

    /// Return one page of root logs and the total number of matching roots.
    async fn root_page(
        &self,
        page: &PaginationParam,
        cached_roots: Vec<request_logs::Model>,
        filter: &RequestLogListQuery,
    ) -> Result<(Vec<request_logs::Model>, u64), RequestLogServiceError> {
        let db_total = RequestLogRepo::count_roots(self.db, filter).await?;
        let total = db_total + cached_roots.len() as u64;
        let left = page.left();
        if left >= total {
            return Ok((Vec::new(), total));
        }

        // A cached root can shift a database row by at most the cached root
        // count, so the requested page only needs database rows starting at
        // `left - cached`.
        let cached = cached_roots.len() as u64;
        let offset = left.saturating_sub(cached);
        let limit = cached.saturating_add(page.size);
        let db_roots = RequestLogRepo::find_roots(self.db, offset, limit, filter).await?;
        Ok((
            merge_root_page(
                cached_roots,
                db_roots,
                left,
                offset,
                page.size,
                filter.sort(),
            ),
            total,
        ))
    }

    /// Attach every descendant of `roots`, merging database and cached rows.
    async fn descendants(
        &self,
        roots: &[request_logs::Model],
        cached: Vec<request_logs::Model>,
    ) -> Result<HashMap<HyUuid, Vec<request_logs::Model>>, RequestLogServiceError> {
        let mut chains: HashMap<HyUuid, Vec<request_logs::Model>> = HashMap::new();
        let mut root_of: HashMap<HyUuid, HyUuid> =
            roots.iter().map(|root| (root.id, root.id)).collect();

        let mut cached_children: HashMap<HyUuid, Vec<request_logs::Model>> = HashMap::new();
        for model in cached {
            if let Some(parent) = model.parent_id {
                cached_children.entry(parent).or_default().push(model);
            }
        }

        let mut current: Vec<HyUuid> = roots.iter().map(|root| root.id).collect();
        while !current.is_empty() {
            let mut children = RequestLogRepo::find_children(self.db, &current).await?;
            for id in &current {
                if let Some(cached) = cached_children.remove(id) {
                    children.extend(cached);
                }
            }
            let mut next = Vec::new();
            for row in children {
                let Some(parent) = row.parent_id else {
                    continue;
                };
                let Some(&root) = root_of.get(&parent) else {
                    continue;
                };
                if root_of.contains_key(&row.id) {
                    continue;
                }
                root_of.insert(row.id, root);
                next.push(row.id);
                chains.entry(root).or_default().push(row);
            }
            current = next;
        }

        for chain in chains.values_mut() {
            chain.sort_by(oldest_cmp);
        }
        Ok(chains)
    }
}

/// A partial request-log update that can be applied to both stores.
trait LogUpdate {
    /// Target status.
    fn status(&self) -> request_logs::Status;

    /// Patch the cached log.
    fn apply(&self, log: &mut request_logs::Model);

    /// Build the equivalent database update.
    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel;

    /// Columns refreshed on an upsert after a failed cache write.
    fn columns(&self) -> &'static [request_logs::Column];
}

impl LogUpdate for AwakedLog {
    fn status(&self) -> request_logs::Status {
        request_logs::Status::Awaked
    }

    fn apply(&self, log: &mut request_logs::Model) {
        log.queue_ms = self.queue_ms;
    }

    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Awaked),
            queue_ms: Set(self.queue_ms),
            ..Default::default()
        }
    }

    fn columns(&self) -> &'static [request_logs::Column] {
        &[
            request_logs::Column::Status,
            request_logs::Column::UpdatedAt,
            request_logs::Column::QueueMs,
        ]
    }
}

impl LogUpdate for SentLog {
    fn status(&self) -> request_logs::Status {
        request_logs::Status::Sent
    }

    fn apply(&self, log: &mut request_logs::Model) {
        log.send_ms = self.send_ms;
    }

    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Sent),
            send_ms: Set(self.send_ms),
            ..Default::default()
        }
    }

    fn columns(&self) -> &'static [request_logs::Column] {
        &[
            request_logs::Column::Status,
            request_logs::Column::UpdatedAt,
            request_logs::Column::SendMs,
        ]
    }
}

impl LogUpdate for OutputtingLog {
    fn status(&self) -> request_logs::Status {
        request_logs::Status::Outputting
    }

    fn apply(&self, log: &mut request_logs::Model) {
        log.ttft_ms = self.ttft_ms;
    }

    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Outputting),
            ttft_ms: Set(self.ttft_ms),
            ..Default::default()
        }
    }

    fn columns(&self) -> &'static [request_logs::Column] {
        &[
            request_logs::Column::Status,
            request_logs::Column::UpdatedAt,
            request_logs::Column::TtftMs,
        ]
    }
}

impl LogUpdate for QueuedLog {
    fn status(&self) -> request_logs::Status {
        request_logs::Status::Queued
    }

    fn apply(&self, log: &mut request_logs::Model) {
        log.model.clone_from(&self.model);
        log.upstream_model.clone_from(&self.upstream_model);
        log.request_endpoint.clone_from(&self.request_endpoint);
        log.upstream_endpoint.clone_from(&self.upstream_endpoint);
        log.router_policy_id = self.router_policy_id;
        log.router_policy_name.clone_from(&self.router_policy_name);
        log.upstream_llm_id = self.upstream_llm_id;
        log.upstream_llm_name.clone_from(&self.upstream_llm_name);
        log.stream = self.stream;
        log.parse_ms = self.parse_ms;
    }

    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Queued),
            model: Set(self.model.clone()),
            upstream_model: Set(self.upstream_model.clone()),
            request_endpoint: Set(self.request_endpoint.clone()),
            upstream_endpoint: Set(self.upstream_endpoint.clone()),
            router_policy_id: Set(self.router_policy_id),
            router_policy_name: Set(self.router_policy_name.clone()),
            upstream_llm_id: Set(self.upstream_llm_id),
            upstream_llm_name: Set(self.upstream_llm_name.clone()),
            stream: Set(self.stream),
            parse_ms: Set(self.parse_ms),
            ..Default::default()
        }
    }

    fn columns(&self) -> &'static [request_logs::Column] {
        &[
            request_logs::Column::Status,
            request_logs::Column::UpdatedAt,
            request_logs::Column::Model,
            request_logs::Column::UpstreamModel,
            request_logs::Column::RequestEndpoint,
            request_logs::Column::UpstreamEndpoint,
            request_logs::Column::RouterPolicyId,
            request_logs::Column::RouterPolicyName,
            request_logs::Column::UpstreamLlmId,
            request_logs::Column::UpstreamLlmName,
            request_logs::Column::Stream,
            request_logs::Column::ParseMs,
        ]
    }
}

impl LogUpdate for CompletedLog {
    fn status(&self) -> request_logs::Status {
        request_logs::Status::Completed
    }

    fn apply(&self, log: &mut request_logs::Model) {
        log.status_code = self.status_code;
        log.error.clone_from(&self.error);
        log.losses.clone_from(&self.losses);
        log.stop_reason.clone_from(&self.stop_reason);
        log.input_tokens = self.input_tokens;
        log.output_tokens = self.output_tokens;
        log.cached_tokens = self.cached_tokens;
        log.cost = self.cost;
        log.output_ms = self.output_ms;
    }

    fn active_model(&self, id: HyUuid) -> request_logs::ActiveModel {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Completed),
            status_code: Set(self.status_code),
            error: Set(self.error.clone()),
            losses: Set(self.losses.clone()),
            stop_reason: Set(self.stop_reason.clone()),
            input_tokens: Set(self.input_tokens),
            output_tokens: Set(self.output_tokens),
            cached_tokens: Set(self.cached_tokens),
            cost: Set(self.cost),
            output_ms: Set(self.output_ms),
            ..Default::default()
        }
    }

    fn columns(&self) -> &'static [request_logs::Column] {
        &[
            request_logs::Column::Status,
            request_logs::Column::UpdatedAt,
            request_logs::Column::StatusCode,
            request_logs::Column::Error,
            request_logs::Column::Losses,
            request_logs::Column::StopReason,
            request_logs::Column::InputTokens,
            request_logs::Column::OutputTokens,
            request_logs::Column::CachedTokens,
            request_logs::Column::Cost,
            request_logs::Column::OutputMs,
        ]
    }
}

/// Maximum character lengths of the `request_logs` varchar columns. Only
/// values not constrained by validation or routing are truncated: session id,
/// User-Agent, model user input, the policy target model id and the upstream
/// stop reason.
const SESSION_ID_MAX_LEN: usize = 256;
const MODEL_MAX_LEN: usize = 256;
const STOP_REASON_MAX_LEN: usize = 64;
const USER_AGENT_MAX_LEN: usize = 512;

/// Build the initial created model for `log`.
fn new_model(log: CreatedLog, now: DateTime<Utc>) -> request_logs::Model {
    request_logs::Model {
        id: HyUuid::new(),
        parent_id: log.parent_id,
        virtual_key_id: log.virtual_key_id,
        // The virtual key name is validated to fit the column.
        virtual_key_name: log.virtual_key_name,
        session_id: log
            .session_id
            .map(|value| truncate_chars(&value, SESSION_ID_MAX_LEN)),
        // The gateway route fixes both the method and the path.
        method: log.method,
        path: log.path,
        status: request_logs::Status::Created,
        client_ip: log.client_ip,
        user_agent: log
            .user_agent
            .map(|value| truncate_chars(&value, USER_AGENT_MAX_LEN)),
        request_params: log.request_params,
        created_at: now,
        updated_at: now,
        ..Default::default()
    }
}

/// Ordering used for the newest-first list: creation time, then id, both
/// descending.
fn newest_cmp(a: &request_logs::Model, b: &request_logs::Model) -> Ordering {
    oldest_cmp(b, a)
}

/// Ordering by total duration ascending, with logs lacking `total_ms` last.
fn total_ms_asc_cmp(a: &request_logs::Model, b: &request_logs::Model) -> Ordering {
    total_ms_cmp(a, b, false)
}

/// Ordering by total duration descending, with logs lacking `total_ms` last.
fn total_ms_desc_cmp(a: &request_logs::Model, b: &request_logs::Model) -> Ordering {
    total_ms_cmp(a, b, true)
}

/// Ordering by total duration with null durations last; ties fall back to
/// creation time and id in the same direction.
fn total_ms_cmp(a: &request_logs::Model, b: &request_logs::Model, descending: bool) -> Ordering {
    let order = match (a.total_ms, b.total_ms) {
        (Some(a), Some(b)) => {
            if descending {
                b.cmp(&a)
            } else {
                a.cmp(&b)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    order.then_with(|| {
        if descending {
            newest_cmp(a, b)
        } else {
            oldest_cmp(a, b)
        }
    })
}

/// Append the unflushed body cache to the persisted body.
fn merge_body(stored: Option<String>, cached: Option<String>) -> Option<String> {
    match (stored, cached) {
        (Some(mut stored), Some(cached)) => {
            stored.push_str(&cached);
            Some(stored)
        }
        (stored, cached) => stored.or(cached),
    }
}

/// Ordering used for retry chains: creation time, then id, both ascending.
fn oldest_cmp(a: &request_logs::Model, b: &request_logs::Model) -> Ordering {
    a.created_at
        .cmp(&b.created_at)
        .then_with(|| a.id.0.cmp(&b.id.0))
}

/// Merge cached roots into a database window and return the requested page.
/// `database_roots` starts at database index `offset` and is ordered by
/// `sort`; cached roots cannot appear before the window start.
fn merge_root_page(
    cached_roots: Vec<request_logs::Model>,
    mut database_roots: Vec<request_logs::Model>,
    left: u64,
    offset: u64,
    size: u64,
    sort: RequestLogSort,
) -> Vec<request_logs::Model> {
    let cmp: fn(&request_logs::Model, &request_logs::Model) -> Ordering = match sort {
        RequestLogSort::CreatedAtAsc => oldest_cmp,
        RequestLogSort::CreatedAtDesc => newest_cmp,
        RequestLogSort::TotalMsAsc => total_ms_asc_cmp,
        RequestLogSort::TotalMsDesc => total_ms_desc_cmp,
    };
    let skip = if offset == 0 {
        // The window starts at the first row: the merged list starts at union
        // position 0.
        database_roots.extend(cached_roots);
        left
    } else {
        let Some(first) = database_roots.first().cloned() else {
            return Vec::new();
        };
        // Union position of the first database row of the window.
        let before = cached_roots
            .iter()
            .filter(|model| cmp(model, &first) == Ordering::Less)
            .count() as u64;
        let prefix = offset + before;
        database_roots.extend(
            cached_roots
                .into_iter()
                .filter(|model| cmp(model, &first) != Ordering::Less),
        );
        left.saturating_sub(prefix)
    };

    database_roots.sort_by(cmp);
    // A concurrent completion can briefly keep the same id in both stores.
    let mut seen = HashSet::new();
    database_roots.retain(|model| seen.insert(model.id));
    database_roots
        .into_iter()
        .skip(PaginationParam::round(skip))
        .take(PaginationParam::round(size))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicBool, Ordering as AtomicOrdering},
        time::Duration,
    };

    use actix_cloud::{
        async_trait,
        memorydb::{MemoryDBError, MemoryDBResult, default::DefaultBackend},
        tokio,
    };
    use sea_orm::{DatabaseConnection, DbBackend, DbErr, MockDatabase, MockRow};

    use super::*;
    use crate::core::{
        entity::{
            request_log_bodies,
            request_logs::{ConversionLosses, RequestParams},
        },
        request_log::{
            body::{BodyKind, cache_key},
            test_support::{at, count_row, id_rows, rows, uid},
        },
    };

    fn model(id: u32, parent: Option<u32>, secs: i64) -> request_logs::Model {
        request_logs::Model {
            id: uid(id),
            parent_id: parent.map(uid),
            created_at: at(secs),
            updated_at: at(secs),
            ..Default::default()
        }
    }

    fn total_ms_model(id: u32, total_ms: Option<i32>) -> request_logs::Model {
        request_logs::Model {
            total_ms,
            ..model(id, None, i64::from(id))
        }
    }

    fn ids(models: &[request_logs::Model]) -> Vec<HyUuid> {
        models.iter().map(|model| model.id).collect()
    }

    /// Memory backend whose reads, writes or key scans can be made to fail.
    struct TestMemoryDB {
        inner: DefaultBackend,
        fail_reads: AtomicBool,
        fail_writes: AtomicBool,
        fail_keys: AtomicBool,
        fail_dels: AtomicBool,
    }

    impl TestMemoryDB {
        fn new() -> Self {
            Self {
                inner: DefaultBackend::new(),
                fail_reads: AtomicBool::new(false),
                fail_writes: AtomicBool::new(false),
                fail_keys: AtomicBool::new(false),
                fail_dels: AtomicBool::new(false),
            }
        }
    }

    fn failure(message: &'static str) -> MemoryDBError {
        MemoryDBError::other(std::io::Error::other(message))
    }

    #[async_trait]
    impl MemoryDB for TestMemoryDB {
        async fn set(&self, key: &str, value: &str) -> MemoryDBResult<()> {
            if self.fail_writes.load(AtomicOrdering::SeqCst) {
                return Err(MemoryDBError::MaxBytesExceeded);
            }
            self.inner.set(key, value).await
        }

        async fn get(&self, key: &str) -> MemoryDBResult<Option<String>> {
            if self.fail_reads.load(AtomicOrdering::SeqCst) {
                return Err(failure("read failure"));
            }
            self.inner.get(key).await
        }

        async fn get_del(&self, key: &str) -> MemoryDBResult<Option<String>> {
            self.inner.get_del(key).await
        }

        async fn get_ex(&self, key: &str, ttl: &Duration) -> MemoryDBResult<Option<String>> {
            self.inner.get_ex(key, ttl).await
        }

        async fn set_ex(&self, key: &str, value: &str, ttl: &Duration) -> MemoryDBResult<()> {
            if self.fail_writes.load(AtomicOrdering::SeqCst) {
                return Err(MemoryDBError::MaxBytesExceeded);
            }
            self.inner.set_ex(key, value, ttl).await
        }

        async fn del(&self, key: &str) -> MemoryDBResult<bool> {
            if self.fail_dels.load(AtomicOrdering::SeqCst) {
                return Err(failure("delete failure"));
            }
            self.inner.del(key).await
        }

        async fn rename(&self, from: &str, to: &str) -> MemoryDBResult<bool> {
            self.inner.rename(from, to).await
        }

        async fn expire(&self, key: &str, ttl: &Duration) -> MemoryDBResult<bool> {
            self.inner.expire(key, ttl).await
        }

        async fn flush(&self) -> MemoryDBResult<()> {
            self.inner.flush().await
        }

        async fn keys(&self, key: &str) -> MemoryDBResult<Vec<String>> {
            if self.fail_keys.load(AtomicOrdering::SeqCst) {
                return Err(failure("key scan failure"));
            }
            self.inner.keys(key).await
        }

        async fn dels(&self, keys: &[String]) -> MemoryDBResult<u64> {
            if self.fail_dels.load(AtomicOrdering::SeqCst) {
                return Err(failure("delete failure"));
            }
            self.inner.dels(keys).await
        }

        async fn incr_by(&self, key: &str, delta: i64) -> MemoryDBResult<i64> {
            if self.fail_writes.load(AtomicOrdering::SeqCst) {
                return Err(MemoryDBError::MaxBytesExceeded);
            }
            self.inner.incr_by(key, delta).await
        }

        async fn ttl(&self, key: &str) -> MemoryDBResult<Option<Duration>> {
            self.inner.ttl(key).await
        }
    }

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(TestMemoryDB::new())
    }

    fn test_memory() -> Arc<TestMemoryDB> {
        Arc::new(TestMemoryDB::new())
    }

    fn created_log() -> CreatedLog {
        CreatedLog {
            virtual_key_id: uid(9_999),
            virtual_key_name: "vk".into(),
            session_id: Some("session".into()),
            method: "POST".into(),
            path: "/anthropic/v1/messages".into(),
            client_ip: Some("127.0.0.1".into()),
            user_agent: Some("test".into()),
            request_params: Some(RequestParams(BTreeMap::from([(
                "stream".into(),
                "true".into(),
            )]))),
            ..Default::default()
        }
    }

    /// TTL used by stage-update tests; distinct from the creation fallback so
    /// refresh behavior is observable.
    fn stage_ttl() -> Duration {
        Duration::from_secs(30)
    }

    fn queued_log() -> QueuedLog {
        QueuedLog {
            model: Some("claude-sonnet-4-5".into()),
            upstream_model: Some("claude-sonnet-4-5-20250929".into()),
            request_endpoint: Some("anthropic.messages".into()),
            upstream_endpoint: Some("anthropic.messages".into()),
            router_policy_id: Some(uid(20)),
            router_policy_name: Some("policy".into()),
            upstream_llm_id: Some(uid(21)),
            upstream_llm_name: Some("upstream".into()),
            stream: true,
            parse_ms: Some(12),
        }
    }

    fn awaked_log() -> AwakedLog {
        AwakedLog { queue_ms: Some(5) }
    }

    fn sent_log() -> SentLog {
        SentLog { send_ms: Some(6) }
    }

    fn outputting_log() -> OutputtingLog {
        OutputtingLog { ttft_ms: Some(7) }
    }

    fn completed_log() -> CompletedLog {
        CompletedLog {
            status_code: Some(200),
            error: None,
            losses: None,
            stop_reason: Some("end_turn".into()),
            input_tokens: Some(10),
            output_tokens: Some(20),
            cached_tokens: Some(3),
            cost: Some(sea_orm::prelude::Decimal::from(42)),
            output_ms: Some(8),
        }
    }

    async fn cached(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Option<request_logs::Model> {
        RequestLogRepo::cache_get(memorydb, id).await.unwrap()
    }

    fn mock(queries: impl IntoIterator<Item = Vec<MockRow>>) -> DatabaseConnection {
        MockDatabase::new(DbBackend::Postgres)
            .append_query_results(queries)
            .into_connection()
    }

    #[test]
    fn new_model_is_created() {
        let log = CreatedLog {
            virtual_key_id: uid(9),
            virtual_key_name: "vk".into(),
            method: "POST".into(),
            path: "/anthropic/v1/messages".into(),
            ..Default::default()
        };
        let now = at(123);
        let model = new_model(log, now);
        assert_eq!(model.status, request_logs::Status::Created);
        assert_eq!(model.created_at, now);
        assert_eq!(model.updated_at, now);
        assert!(model.parent_id.is_none());
        assert!(model.total_tokens.is_none());
    }

    #[test]
    fn new_model_truncates_oversized_fields() {
        let log = CreatedLog {
            virtual_key_id: uid(9),
            virtual_key_name: "vk".into(),
            session_id: Some("s".repeat(300)),
            method: "POST".into(),
            path: "/anthropic/v1/messages".into(),
            user_agent: Some("u".repeat(600)),
            ..Default::default()
        };
        let model = new_model(log, at(123));
        assert_eq!(model.virtual_key_name, "vk");
        assert_eq!(model.method, "POST");
        assert_eq!(model.path, "/anthropic/v1/messages");
        assert_eq!(
            model.session_id.map(|value| value.chars().count()),
            Some(SESSION_ID_MAX_LEN)
        );
        assert_eq!(
            model.user_agent.map(|value| value.chars().count()),
            Some(USER_AGENT_MAX_LEN)
        );
    }

    #[test]
    fn truncate_chars_counts_characters() {
        assert_eq!(truncate_chars("abc", 5), "abc");
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abcd", 3), "abc");
        assert_eq!(truncate_chars("你好世界", 2), "你好");
        assert_eq!(truncate_chars("你好世界", 0), "");
    }

    #[test]
    fn merge_orders_ascending() {
        let cached = vec![model(3, None, 200)];
        let database = vec![model(1, None, 100), model(2, None, 300)];
        let page = merge_root_page(cached, database, 0, 0, 3, RequestLogSort::CreatedAtAsc);
        assert_eq!(ids(&page), [uid(1), uid(3), uid(2)]);
    }

    #[test]
    fn merge_interleaves_ascending_with_offset() {
        // Ascending union: D1 20, D2 40, D3 60, C6 70, D4 80, C7 90.
        // Page 3 (left 4, size 2) is D4 + C7; the DB window starts at D3.
        let cached = [model(6, None, 70), model(7, None, 90)];
        // The database window passed to the merge already starts at `offset`.
        let window = vec![model(3, None, 60), model(4, None, 80)];
        let page = merge_root_page(
            cached.to_vec(),
            window,
            4,
            2,
            2,
            RequestLogSort::CreatedAtAsc,
        );
        assert_eq!(ids(&page), [uid(4), uid(7)]);
    }

    #[test]
    fn sorts_by_id_when_created_at_ties() {
        let mut models = vec![model(1, None, 100), model(2, None, 100)];
        models.sort_by(newest_cmp);
        assert_eq!(ids(&models), [uid(2), uid(1)]);
        models.sort_by(oldest_cmp);
        assert_eq!(ids(&models), [uid(1), uid(2)]);
    }

    #[test]
    fn total_ms_sort_puts_null_duration_last() {
        let mut models = vec![
            total_ms_model(1, None),
            total_ms_model(2, Some(30)),
            total_ms_model(3, Some(10)),
        ];
        models.sort_by(total_ms_asc_cmp);
        assert_eq!(ids(&models), [uid(3), uid(2), uid(1)]);

        models.sort_by(total_ms_desc_cmp);
        assert_eq!(ids(&models), [uid(2), uid(3), uid(1)]);
    }

    #[test]
    fn merge_total_ms_keeps_null_durations_last() {
        let cached = vec![total_ms_model(10, None)];
        let database = vec![total_ms_model(1, Some(10)), total_ms_model(2, Some(20))];
        let page = merge_root_page(cached, database, 0, 0, 3, RequestLogSort::TotalMsAsc);
        assert_eq!(ids(&page), [uid(1), uid(2), uid(10)]);
    }

    #[test]
    fn merge_interleaves_cached_and_database_roots() {
        // Union (newest first): D1 100, C6 90, D2 80, D3 60, C7 50, D4 40,
        // D5 20. Page 3 (left 4, size 2) is C7 + D4.
        let cached = [model(6, None, 90), model(7, None, 50)];
        let database = vec![model(3, None, 60), model(4, None, 40), model(5, None, 20)];
        let page = merge_root_page(
            cached.to_vec(),
            database,
            4,
            2,
            2,
            RequestLogSort::CreatedAtDesc,
        );
        assert_eq!(ids(&page), [uid(7), uid(4)]);
    }

    #[test]
    fn merge_starts_at_global_top_when_offset_is_zero() {
        // Union: D1 100, C6 90, D2 80, D3 60, C7 50. Page 2 is D2 + D3.
        let cached = [model(6, None, 90), model(7, None, 50)];
        let database = vec![model(1, None, 100), model(2, None, 80), model(3, None, 60)];
        let page = merge_root_page(
            cached.to_vec(),
            database,
            2,
            0,
            2,
            RequestLogSort::CreatedAtDesc,
        );
        assert_eq!(ids(&page), [uid(2), uid(3)]);
    }

    #[test]
    fn merge_handles_page_inside_cached_region() {
        // All cached roots are newer than the only database row; page 2 sits
        // entirely in the cached region.
        let cached = [model(6, None, 90), model(7, None, 80), model(8, None, 70)];
        let database = vec![model(1, None, 10)];
        let page = merge_root_page(
            cached.to_vec(),
            database,
            1,
            0,
            2,
            RequestLogSort::CreatedAtDesc,
        );
        assert_eq!(ids(&page), [uid(7), uid(8)]);
    }

    #[test]
    fn merge_handles_last_page() {
        // Union: D1 100, C6 90, D2 80, D3 60, C7 50, D4 40. Last page is
        // C7 + D4.
        let cached = [model(6, None, 90), model(7, None, 50)];
        let database = vec![model(3, None, 60), model(4, None, 40)];
        let page = merge_root_page(
            cached.to_vec(),
            database,
            4,
            2,
            2,
            RequestLogSort::CreatedAtDesc,
        );
        assert_eq!(ids(&page), [uid(7), uid(4)]);
    }

    #[test]
    fn pagination_has_no_gaps_or_duplicates() {
        let database: Vec<_> = (0..10)
            .map(|i| model(i + 1, None, 100 - i64::from(i) * 10))
            .collect();
        let cached = [
            model(101, None, 95),
            model(102, None, 75),
            model(103, None, 45),
        ];
        let mut expected: Vec<_> = database.iter().chain(cached.iter()).cloned().collect();
        expected.sort_by(newest_cmp);

        let size = 3;
        let total = database.len() as u64 + cached.len() as u64;
        let mut actual = Vec::new();
        for page in 1..=total.div_ceil(size) {
            let pagination = PaginationParam { page, size };
            let left = pagination.left();
            let offset = left.saturating_sub(cached.len() as u64);
            let window: Vec<_> = database
                .iter()
                .skip(offset as usize)
                .take((cached.len() as u64 + size) as usize)
                .cloned()
                .collect();
            actual.extend(merge_root_page(
                cached.to_vec(),
                window,
                left,
                offset,
                size,
                RequestLogSort::CreatedAtDesc,
            ));
        }
        assert_eq!(ids(&actual), ids(&expected));
    }

    // --- lifecycle ---

    #[actix_cloud::tokio::test]
    async fn create_stores_a_created_log_in_the_cache() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres).into_connection();
        let service = RequestLogService::new(&db, memorydb.clone());

        let created = service.mark_created(created_log()).await.unwrap();

        assert_eq!(created.status, request_logs::Status::Created);
        assert_eq!(created.created_at, created.updated_at);
        assert_eq!(created.virtual_key_name, "vk");
        assert_eq!(created.session_id.as_deref(), Some("session"));
        assert_eq!(created.method, "POST");
        assert_eq!(created.path, "/anthropic/v1/messages");
        assert_eq!(
            created
                .request_params
                .as_ref()
                .and_then(|params| params.0.get("stream"))
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(cached(&memorydb, created.id).await, Some(created.clone()));
        let remaining = memorydb
            .ttl(&format!("request-log:{}", created.id))
            .await
            .unwrap()
            .expect("created log has a ttl");
        assert!(remaining > Duration::from_secs(59), "{remaining:?}");
        assert!(remaining <= DEFAULT_CACHE_TTL, "{remaining:?}");
        assert!(db.clone().into_transaction_log().is_empty());
    }

    #[actix_cloud::tokio::test]
    async fn create_falls_back_to_database_when_cache_write_fails() {
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new().max_bytes(Some(1)));
        let db = mock([rows([model(500, None, 1)])]);
        let service = RequestLogService::new(&db, memorydb.clone());

        let created = service.mark_created(created_log()).await.unwrap();

        assert_eq!(cached(&memorydb, created.id).await, None);
        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"INSERT INTO "request_logs""#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn lifecycle_keeps_the_log_in_the_cache_until_completion() {
        let memorydb = memory();
        let db = mock([rows([model(500, None, 1)])]);
        let service = RequestLogService::new(&db, memorydb.clone());
        let created = service.mark_created(created_log()).await.unwrap();
        assert_eq!(created.status, request_logs::Status::Created);

        service
            .mark_queued(created.id, queued_log(), stage_ttl())
            .await
            .unwrap();
        let queued = cached(&memorydb, created.id).await.unwrap();
        assert_eq!(queued.status, request_logs::Status::Queued);
        assert_eq!(queued.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(
            queued.upstream_model.as_deref(),
            Some("claude-sonnet-4-5-20250929")
        );
        assert_eq!(
            queued.request_endpoint.as_deref(),
            Some("anthropic.messages")
        );
        assert_eq!(
            queued.upstream_endpoint.as_deref(),
            Some("anthropic.messages")
        );
        assert_eq!(queued.router_policy_id, Some(uid(20)));
        assert_eq!(queued.router_policy_name.as_deref(), Some("policy"));
        assert_eq!(queued.upstream_llm_id, Some(uid(21)));
        assert_eq!(queued.upstream_llm_name.as_deref(), Some("upstream"));
        assert!(queued.stream);
        assert_eq!(queued.parse_ms, Some(12));

        service
            .mark_awaked(created.id, awaked_log(), stage_ttl())
            .await
            .unwrap();
        let awaked = cached(&memorydb, created.id).await.unwrap();
        assert_eq!(awaked.status, request_logs::Status::Awaked);
        assert_eq!(awaked.queue_ms, Some(5));

        service
            .mark_sent(created.id, sent_log(), stage_ttl())
            .await
            .unwrap();
        let sent = cached(&memorydb, created.id).await.unwrap();
        assert_eq!(sent.status, request_logs::Status::Sent);
        assert_eq!(sent.send_ms, Some(6));
        assert!(sent.updated_at >= created.created_at);

        service
            .mark_outputting(created.id, outputting_log(), stage_ttl())
            .await
            .unwrap();
        let outputting = cached(&memorydb, created.id).await.unwrap();
        assert_eq!(outputting.status, request_logs::Status::Outputting);
        assert_eq!(outputting.ttft_ms, Some(7));

        assert!(db.clone().into_transaction_log().is_empty());

        service
            .mark_completed(created.id, completed_log())
            .await
            .unwrap();
        assert_eq!(cached(&memorydb, created.id).await, None);
        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains("ON CONFLICT"), "{sql}");
        for column in [
            "status_code",
            "error",
            "stop_reason",
            "input_tokens",
            "output_tokens",
            "cached_tokens",
            "output_ms",
        ] {
            assert!(
                sql.contains(&format!(r#""{column}" = "excluded"."{column}""#)),
                "missing update of {column}: {sql}"
            );
        }
    }

    #[actix_cloud::tokio::test]
    async fn stage_updates_refresh_the_cache_ttl() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres).into_connection();
        let service = RequestLogService::new(&db, memorydb.clone());
        let created = service.mark_created(created_log()).await.unwrap();

        let ttl = Duration::from_secs(5);
        service
            .mark_queued(created.id, queued_log(), ttl)
            .await
            .unwrap();

        let remaining = memorydb
            .ttl(&format!("request-log:{}", created.id))
            .await
            .unwrap()
            .expect("queued log has a ttl");
        assert!(remaining > Duration::from_secs(4), "{remaining:?}");
        assert!(remaining <= ttl, "{remaining:?}");
        assert!(db.clone().into_transaction_log().is_empty());
    }

    #[actix_cloud::tokio::test]
    async fn mark_queued_updates_the_database_when_the_cache_misses() {
        let memorydb = memory();
        let persisted = model(1, None, 100);
        let db = mock([rows([persisted.clone()])]);
        let service = RequestLogService::new(&db, memorydb);

        service
            .mark_queued(persisted.id, queued_log(), stage_ttl())
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"UPDATE "request_logs" SET"#), "{sql}");
        for column in [
            r#""model""#,
            r#""upstream_model""#,
            r#""request_endpoint""#,
            r#""upstream_endpoint""#,
            r#""router_policy_id""#,
            r#""router_policy_name""#,
            r#""upstream_llm_id""#,
            r#""upstream_llm_name""#,
            r#""stream""#,
            r#""parse_ms""#,
            r#""status""#,
        ] {
            assert!(sql.contains(column), "missing {column}: {sql}");
        }
    }

    #[actix_cloud::tokio::test]
    async fn mark_queued_upserts_all_fields_when_cache_write_fails() {
        let memorydb = test_memory();
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let db = mock([rows([model(500, None, 1)])]);
        let service = RequestLogService::new(&db, memory.clone());
        let created = service.mark_created(created_log()).await.unwrap();

        memorydb.fail_writes.store(true, AtomicOrdering::SeqCst);
        service
            .mark_queued(created.id, queued_log(), stage_ttl())
            .await
            .unwrap();

        assert_eq!(cached(&memory, created.id).await, None);
        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains("ON CONFLICT"), "{sql}");
        for column in [
            "model",
            "upstream_model",
            "request_endpoint",
            "upstream_endpoint",
            "router_policy_id",
            "router_policy_name",
            "upstream_llm_id",
            "upstream_llm_name",
            "stream",
            "parse_ms",
            "status",
            "updated_at",
        ] {
            assert!(
                sql.contains(&format!(r#""{column}" = "excluded"."{column}""#)),
                "missing update of {column}: {sql}"
            );
        }
    }

    #[actix_cloud::tokio::test]
    async fn transition_updates_the_database_when_the_cache_misses() {
        let memorydb = memory();
        let persisted = model(1, None, 100);
        let db = mock([rows([persisted.clone()])]);
        let service = RequestLogService::new(&db, memorydb);

        service
            .mark_sent(persisted.id, sent_log(), stage_ttl())
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"UPDATE "request_logs" SET"#), "{sql}");
        assert!(sql.contains(r#""status""#), "{sql}");
        assert!(sql.contains(r#""updated_at""#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn transition_reports_not_found_when_the_database_has_no_row() {
        let memorydb = memory();
        let db = mock([Vec::<MockRow>::new()]);
        let service = RequestLogService::new(&db, memorydb);

        let err = service
            .mark_sent(uid(1), sent_log(), stage_ttl())
            .await
            .unwrap_err();
        assert!(matches!(err, RequestLogServiceError::NotFound));
    }

    #[actix_cloud::tokio::test]
    async fn transition_falls_back_to_the_database_when_cache_read_fails() {
        let memorydb = test_memory();
        memorydb.fail_reads.store(true, AtomicOrdering::SeqCst);
        let persisted = model(1, None, 100);
        let db = mock([rows([persisted.clone()])]);
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let service = RequestLogService::new(&db, memory);

        service
            .mark_sent(persisted.id, sent_log(), stage_ttl())
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        assert!(
            transaction_log[0].statements()[0]
                .sql
                .starts_with(r#"UPDATE "request_logs" SET"#)
        );
    }

    #[actix_cloud::tokio::test]
    async fn transition_falls_back_to_the_database_when_cache_write_fails() {
        let memorydb = test_memory();
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let db = mock([
            rows([model(500, None, 1)]), // mark_sent upsert
            rows([model(1, None, 2)]),   // mark_outputting update
            rows([model(1, None, 3)]),   // complete update
        ]);
        let service = RequestLogService::new(&db, memory.clone());
        let created = service.mark_created(created_log()).await.unwrap();

        memorydb.fail_writes.store(true, AtomicOrdering::SeqCst);
        service
            .mark_sent(created.id, sent_log(), stage_ttl())
            .await
            .unwrap();
        assert_eq!(cached(&memory, created.id).await, None);
        service
            .mark_outputting(created.id, outputting_log(), stage_ttl())
            .await
            .unwrap();
        service
            .mark_completed(created.id, completed_log())
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 3);
        assert!(
            transaction_log[0].statements()[0]
                .sql
                .contains("ON CONFLICT")
        );
        assert!(
            transaction_log[1].statements()[0]
                .sql
                .starts_with(r#"UPDATE "request_logs" SET"#)
        );
        assert!(
            transaction_log[2].statements()[0]
                .sql
                .starts_with(r#"UPDATE "request_logs" SET"#)
        );
    }

    #[actix_cloud::tokio::test]
    async fn transition_drops_cache_when_cache_write_and_database_fail() {
        let memorydb = test_memory();
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .into_connection();
        let service = RequestLogService::new(&db, memory.clone());
        let created = service.mark_created(created_log()).await.unwrap();

        memorydb.fail_writes.store(true, AtomicOrdering::SeqCst);
        assert!(
            service
                .mark_sent(created.id, sent_log(), stage_ttl())
                .await
                .is_err()
        );
        memorydb.fail_writes.store(false, AtomicOrdering::SeqCst);
        assert_eq!(cached(&memory, created.id).await, None);
    }

    // --- list ---

    #[actix_cloud::tokio::test]
    async fn list_returns_an_empty_page_without_logs() {
        let memorydb = memory();
        let db = mock([vec![count_row(0)]]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert!(logs.is_empty());
        assert_eq!(total, 0);
        assert_eq!(db.clone().into_transaction_log().len(), 1);
    }

    #[actix_cloud::tokio::test]
    async fn list_returns_database_roots_with_chains() {
        let memorydb = memory();
        let root = model(1, None, 100);
        let child = model(2, Some(1), 90);
        let db = mock([
            vec![count_row(1)],
            rows([root.clone()]),
            rows([child.clone()]),
            Vec::<MockRow>::new(),
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert_eq!(total, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].log, RequestLogListRespData::from(root));
        assert_eq!(logs[0].chain, [RequestLogListRespData::from(child)]);
    }

    #[actix_cloud::tokio::test]
    async fn list_merges_cached_roots_with_database_roots() {
        let memorydb = memory();
        let cached_a = model(10, None, 90);
        let cached_b = model(11, None, 50);
        RequestLogRepo::cache_set(&memorydb, &cached_a)
            .await
            .unwrap();
        RequestLogRepo::cache_set(&memorydb, &cached_b)
            .await
            .unwrap();
        let db_root = model(1, None, 100);
        let db = mock([
            Vec::<MockRow>::new(),   // find_ids: neither cached root persisted
            vec![count_row(1)],      // count_roots
            rows([db_root.clone()]), // root window
            Vec::<MockRow>::new(),   // find_children
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(
                PaginationParam { page: 1, size: 2 },
                RequestLogListQuery::default(),
            )
            .await
            .unwrap();

        assert_eq!(total, 3);
        assert_eq!(
            logs.iter().map(|item| item.log.id).collect::<Vec<_>>(),
            [db_root.id, cached_a.id]
        );
        assert!(logs.iter().all(|item| item.chain.is_empty()));
    }

    #[actix_cloud::tokio::test]
    async fn list_merges_cached_roots_on_a_later_page() {
        let memorydb = memory();
        let cached_a = model(10, None, 90);
        let cached_b = model(11, None, 50);
        RequestLogRepo::cache_set(&memorydb, &cached_a)
            .await
            .unwrap();
        RequestLogRepo::cache_set(&memorydb, &cached_b)
            .await
            .unwrap();
        let db_roots = [
            model(1, None, 100),
            model(2, None, 80),
            model(3, None, 60),
            model(4, None, 40),
            model(5, None, 20),
        ];
        // Union: D1 100, C10 90, D2 80, D3 60, C11 50, D4 40, D5 20.
        // Page 3 (left 4, size 2) is C11 + D4; the window starts at D3.
        let db = mock([
            Vec::<MockRow>::new(), // find_ids
            vec![count_row(5)],
            rows([
                db_roots[2].clone(),
                db_roots[3].clone(),
                db_roots[4].clone(),
            ]),
            Vec::<MockRow>::new(), // find_children
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(
                PaginationParam { page: 3, size: 2 },
                RequestLogListQuery::default(),
            )
            .await
            .unwrap();

        assert_eq!(total, 7);
        assert_eq!(
            logs.iter().map(|item| item.log.id).collect::<Vec<_>>(),
            [cached_b.id, db_roots[3].id]
        );
        let transaction_log = db.clone().into_transaction_log();
        let find_roots_sql = &transaction_log[2].statements()[0].sql;
        assert!(find_roots_sql.contains("OFFSET"), "{find_roots_sql}");
        assert!(find_roots_sql.contains("LIMIT"), "{find_roots_sql}");
    }

    #[actix_cloud::tokio::test]
    async fn list_attaches_cached_children_to_database_roots() {
        let memorydb = memory();
        let root = model(1, None, 100);
        let child = model(2, Some(1), 90);
        RequestLogRepo::cache_set(&memorydb, &child).await.unwrap();
        let db = mock([
            Vec::<MockRow>::new(), // find_ids
            vec![count_row(1)],
            rows([root.clone()]),
            Vec::<MockRow>::new(), // find_children(root)
            Vec::<MockRow>::new(), // find_children(child)
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert_eq!(total, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].log, RequestLogListRespData::from(root));
        assert_eq!(logs[0].chain, [RequestLogListRespData::from(child)]);
    }

    #[actix_cloud::tokio::test]
    async fn list_builds_cached_chains_and_ignores_orphans() {
        let memorydb = memory();
        let cached_root = model(10, None, 90);
        let cached_child = model(11, Some(10), 95);
        let cached_grandchild = model(12, Some(11), 96);
        let orphan = model(13, Some(99), 94);
        for log in [&cached_root, &cached_child, &cached_grandchild, &orphan] {
            RequestLogRepo::cache_set(&memorydb, log).await.unwrap();
        }
        let db_root = model(1, None, 100);
        let db = mock([
            Vec::<MockRow>::new(),   // find_ids
            vec![count_row(1)],      // count_roots
            rows([db_root.clone()]), // root window
            Vec::<MockRow>::new(),   // find_children([db_root, cached_root])
            Vec::<MockRow>::new(),   // find_children([cached_child])
            Vec::<MockRow>::new(),   // find_children([cached_grandchild])
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(
                PaginationParam { page: 1, size: 2 },
                RequestLogListQuery::default(),
            )
            .await
            .unwrap();

        assert_eq!(total, 2);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].log.id, db_root.id);
        assert!(logs[0].chain.is_empty());
        assert_eq!(logs[1].log.id, cached_root.id);
        assert_eq!(
            logs[1].chain,
            [
                RequestLogListRespData::from(cached_child),
                RequestLogListRespData::from(cached_grandchild),
            ]
        );
        // `orphan` has a parent that is not on the page, so it is not attached.
        assert!(
            logs.iter()
                .flat_map(|item| item.chain.iter())
                .all(|log| log.id != orphan.id)
        );
    }

    #[actix_cloud::tokio::test]
    async fn list_ignores_cached_copies_of_persisted_logs() {
        let memorydb = memory();
        let cached_copy = model(1, None, 100);
        RequestLogRepo::cache_set(&memorydb, &cached_copy)
            .await
            .unwrap();
        let persisted = model(1, None, 100);
        let db = mock([
            id_rows([cached_copy.id]), // find_ids
            vec![count_row(1)],
            rows([persisted.clone()]),
            Vec::<MockRow>::new(), // find_children
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert_eq!(total, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].log, RequestLogListRespData::from(persisted));
        assert!(logs[0].chain.is_empty());
    }

    #[actix_cloud::tokio::test]
    async fn list_page_beyond_the_total_is_empty() {
        let memorydb = memory();
        RequestLogRepo::cache_set(&memorydb, &model(10, None, 100))
            .await
            .unwrap();
        let db = mock([Vec::<MockRow>::new(), vec![count_row(0)]]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(
                PaginationParam { page: 2, size: 10 },
                RequestLogListQuery::default(),
            )
            .await
            .unwrap();

        assert!(logs.is_empty());
        assert_eq!(total, 1);
        // Only find_ids and count_roots were executed.
        assert_eq!(db.clone().into_transaction_log().len(), 2);
    }

    #[actix_cloud::tokio::test]
    async fn list_falls_back_to_the_database_when_the_cache_is_unavailable() {
        let memorydb = test_memory();
        memorydb.fail_keys.store(true, AtomicOrdering::SeqCst);
        let root = model(1, None, 100);
        let db = mock([
            vec![count_row(1)],
            rows([root.clone()]),
            Vec::<MockRow>::new(), // find_children
        ]);
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let service = RequestLogService::new(&db, memory);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert_eq!(total, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].log, RequestLogListRespData::from(root));
    }

    #[actix_cloud::tokio::test]
    async fn list_chain_ignores_cycles() {
        let memorydb = memory();
        let root = model(1, None, 100);
        let child = model(2, Some(1), 90);
        let cycle = model(1, Some(2), 100);
        let db = mock([
            vec![count_row(1)],
            rows([root.clone()]),
            rows([child.clone()]),
            rows([cycle]),
        ]);
        let service = RequestLogService::new(&db, memorydb);

        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();

        assert_eq!(total, 1);
        assert_eq!(logs[0].chain, [RequestLogListRespData::from(child)]);
    }

    #[test]
    fn list_chain_serializes_flat_model_fields() {
        let mut root = model(1, None, 100);
        root.session_id = Some("session".into());
        root.user_agent = Some("test-agent".into());
        root.request_params = Some(RequestParams(BTreeMap::from([(
            "stream".into(),
            "true".into(),
        )])));
        root.stop_reason = Some("end_turn".into());
        root.losses = Some(ConversionLosses(vec![nazgul::Loss {
            path: "/messages/0".into(),
            kind: nazgul::LossKind::Dropped,
            description: "dropped".into(),
            value: None,
        }]));
        let mut child = model(2, Some(1), 90);
        child.session_id = root.session_id.clone();
        child.user_agent = root.user_agent.clone();
        child.request_params = root.request_params.clone();
        child.stop_reason = root.stop_reason.clone();
        child.losses = root.losses.clone();

        let value = serde_json::to_value(RequestLogListChain {
            log: root.clone().into(),
            chain: vec![child.clone().into()],
        })
        .unwrap();

        assert_eq!(value["id"], serde_json::Value::String(root.id.to_string()));
        assert_eq!(value["status"], "created");
        assert_eq!(value["chain"].as_array().unwrap().len(), 1);
        assert_eq!(
            value["chain"][0]["id"],
            serde_json::Value::String(child.id.to_string())
        );
        // Fields only exposed by the detail endpoint are omitted from the
        // root and every retry log.
        for field in [
            "session_id",
            "user_agent",
            "request_params",
            "losses",
            "stop_reason",
        ] {
            assert!(value.get(field).is_none(), "root includes {field}");
            assert!(
                value["chain"][0].get(field).is_none(),
                "chain includes {field}"
            );
        }
    }

    // --- failures ---

    #[actix_cloud::tokio::test]
    async fn mark_completed_succeeds_when_cache_delete_fails() {
        let memorydb = test_memory();
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        // `create` only touches the cache; this connection is never queried.
        let created = RequestLogService::new(
            &MockDatabase::new(DbBackend::Postgres).into_connection(),
            memory.clone(),
        )
        .mark_created(created_log())
        .await
        .unwrap();

        let persisted = created.clone();
        let db = mock([
            rows([persisted.clone()]), // complete upsert
            id_rows([created.id]),     // list find_ids
            vec![count_row(1)],
            rows([persisted.clone()]), // list fetch_page
            Vec::<MockRow>::new(),     // find_children
        ]);
        let service = RequestLogService::new(&db, memory.clone());

        memorydb.fail_dels.store(true, AtomicOrdering::SeqCst);
        service
            .mark_completed(created.id, completed_log())
            .await
            .unwrap();
        // The best-effort delete failed, so the stale cache copy remains.
        assert!(cached(&memory, created.id).await.is_some());

        // The persisted copy wins and is not duplicated.
        let (logs, total) = service
            .list(PaginationParam::default(), RequestLogListQuery::default())
            .await
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].log.id, created.id);
    }

    #[actix_cloud::tokio::test]
    async fn mark_completed_drops_cache_after_a_cache_read_failure() {
        let memorydb = test_memory();
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let created = RequestLogService::new(
            &MockDatabase::new(DbBackend::Postgres).into_connection(),
            memory.clone(),
        )
        .mark_created(created_log())
        .await
        .unwrap();

        let db = mock([rows([model(1, None, 1)])]);
        let service = RequestLogService::new(&db, memory.clone());
        memorydb.fail_reads.store(true, AtomicOrdering::SeqCst);
        service
            .mark_completed(created.id, completed_log())
            .await
            .unwrap();

        memorydb.fail_reads.store(false, AtomicOrdering::SeqCst);
        assert_eq!(cached(&memory, created.id).await, None);
    }

    #[actix_cloud::tokio::test]
    async fn create_propagates_database_failure_after_cache_failure() {
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new().max_bytes(Some(1)));
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .into_connection();
        let service = RequestLogService::new(&db, memorydb);

        let err = service.mark_created(created_log()).await.unwrap_err();
        assert!(matches!(err, RequestLogServiceError::Other(_)));
    }

    #[actix_cloud::tokio::test]
    async fn transition_propagates_database_failure() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .into_connection();
        let service = RequestLogService::new(&db, memorydb);

        assert!(
            service
                .mark_sent(uid(1), sent_log(), stage_ttl())
                .await
                .is_err()
        );
    }

    #[actix_cloud::tokio::test]
    async fn mark_completed_propagates_database_failure_and_drops_cache() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .into_connection();
        let service = RequestLogService::new(&db, memorydb.clone());
        let created = service.mark_created(created_log()).await.unwrap();

        assert!(
            service
                .mark_completed(created.id, completed_log())
                .await
                .is_err()
        );
        assert!(cached(&memorydb, created.id).await.is_none());
    }

    #[actix_cloud::tokio::test]
    async fn transition_reports_not_found_after_cache_read_failure() {
        let memorydb = test_memory();
        memorydb.fail_reads.store(true, AtomicOrdering::SeqCst);
        let db = mock([Vec::<MockRow>::new()]);
        let memory: Arc<dyn MemoryDB> = memorydb.clone();
        let service = RequestLogService::new(&db, memory);

        let err = service
            .mark_sent(uid(1), sent_log(), stage_ttl())
            .await
            .unwrap_err();
        assert!(matches!(err, RequestLogServiceError::NotFound));
    }

    #[actix_cloud::tokio::test]
    async fn list_propagates_database_failure() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("database down".into())])
            .into_connection();
        let service = RequestLogService::new(&db, memorydb);

        assert!(
            service
                .list(PaginationParam::default(), RequestLogListQuery::default())
                .await
                .is_err()
        );
    }

    #[actix_cloud::tokio::test]
    async fn detail_returns_persisted_log_and_bodies() {
        let mut log = model(1, None, 100);
        log.status = request_logs::Status::Completed;
        let body = request_log_bodies::Model {
            id: uid(9),
            request_log_id: log.id,
            request_body: Some("request".into()),
            response_body: Some("response".into()),
            created_at: at(100),
            updated_at: at(100),
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rows(vec![log.clone()]), rows(vec![body])])
            .into_connection();
        let memorydb = memory();
        // Completed logs use the persisted body only; a stale cache is ignored.
        memorydb
            .set(&cache_key(log.id, BodyKind::Request), "stale-cache")
            .await
            .unwrap();
        let service = RequestLogService::new(&db, memorydb);

        let detail = service.detail(log.id).await.unwrap().unwrap();
        assert_eq!(detail.log.id, log.id);
        assert_eq!(detail.request_body.as_deref(), Some("request"));
        assert_eq!(detail.response_body.as_deref(), Some("response"));
    }

    #[actix_cloud::tokio::test]
    async fn detail_merges_in_flight_cached_bodies() {
        let mut log = model(1, None, 100);
        log.status = request_logs::Status::Outputting;
        let body = request_log_bodies::Model {
            id: uid(9),
            request_log_id: log.id,
            request_body: Some("request".into()),
            response_body: Some("response".into()),
            created_at: at(100),
            updated_at: at(100),
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([rows(vec![log.clone()]), rows(vec![body])])
            .into_connection();
        let memorydb = memory();
        memorydb
            .set(&cache_key(log.id, BodyKind::Request), "tail")
            .await
            .unwrap();
        memorydb
            .set(&cache_key(log.id, BodyKind::Response), "tail2")
            .await
            .unwrap();
        let service = RequestLogService::new(&db, memorydb);

        let detail = service.detail(log.id).await.unwrap().unwrap();
        assert_eq!(detail.request_body.as_deref(), Some("requesttail"));
        assert_eq!(detail.response_body.as_deref(), Some("responsetail2"));
    }

    #[actix_cloud::tokio::test]
    async fn detail_retry_log_uses_the_root_request_body() {
        let mut root = model(1, None, 100);
        root.status = request_logs::Status::Completed;
        let mut first = model(2, Some(1), 101);
        first.status = request_logs::Status::Completed;
        let mut retry = model(3, Some(2), 102);
        retry.status = request_logs::Status::Completed;
        let retry_body = request_log_bodies::Model {
            id: uid(10),
            request_log_id: retry.id,
            request_body: None,
            response_body: Some("retry response".into()),
            created_at: at(102),
            updated_at: at(102),
        };
        let root_body = request_log_bodies::Model {
            id: uid(11),
            request_log_id: root.id,
            request_body: Some("root request".into()),
            response_body: None,
            created_at: at(100),
            updated_at: at(100),
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                rows(vec![retry.clone()]), // find_by_id(retry)
                rows(vec![first]),         // parent
                rows(vec![root.clone()]),  // root
                rows(vec![retry_body]),    // retry response body
                rows(vec![root_body]),     // root request body
            ])
            .into_connection();
        let service = RequestLogService::new(&db, memory());

        let detail = service.detail(retry.id).await.unwrap().unwrap();
        assert_eq!(detail.log.id, retry.id);
        assert_eq!(detail.request_body.as_deref(), Some("root request"));
        assert_eq!(detail.response_body.as_deref(), Some("retry response"));
    }

    #[actix_cloud::tokio::test]
    async fn detail_cache_only_log_has_no_bodies() {
        let mut log = model(1, None, 100);
        log.status = request_logs::Status::Outputting;
        let memorydb = memory();
        RequestLogRepo::cache_set(&memorydb, &log).await.unwrap();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<MockRow>::new()])
            .into_connection();
        let service = RequestLogService::new(&db, memorydb);

        let detail = service.detail(log.id).await.unwrap().unwrap();
        assert_eq!(detail.log.id, log.id);
        assert_eq!(detail.request_body, None);
        assert_eq!(detail.response_body, None);
    }
}
