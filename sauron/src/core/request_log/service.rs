use std::collections::{HashMap, HashSet};

use actix_cloud::{
    anyhow,
    chrono::{DateTime, Utc},
};
use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam, TimeParam},
};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, Order, QueryFilter};

use crate::core::{
    entity::{request_log_bodies, request_logs},
    request_log::{AttemptTimings, NewRequestLog, RequestLogListQuery, repo::RequestLogRepo},
};

#[derive(Debug, thiserror::Error)]
pub enum RequestLogServiceError {
    #[error("request log not found")]
    NotFound,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// A root request log together with its retry chain, oldest first.
pub struct RequestLogChain {
    pub root: request_logs::Model,
    pub chain: Vec<request_logs::Model>,
}

pub struct RequestLogService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> RequestLogService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// Insert a new request log entry.
    pub async fn create(
        &self,
        log: NewRequestLog,
    ) -> Result<request_logs::Model, RequestLogServiceError> {
        Ok(RequestLogRepo::create(self.db, log).await?)
    }

    /// Insert a new queued attempt; `total_ms` is written only on completion.
    pub async fn create_attempt(
        &self,
        log: NewRequestLog,
    ) -> Result<request_logs::Model, RequestLogServiceError> {
        Ok(RequestLogRepo::create_attempt(self.db, log).await?)
    }

    /// Insert the empty raw body row of log `id`.
    pub async fn create_bodies(
        &self,
        id: HyUuid,
    ) -> Result<request_log_bodies::Model, RequestLogServiceError> {
        Ok(RequestLogRepo::create_bodies(self.db, id).await?)
    }

    /// Find the raw body row of log `id`.
    pub async fn find_bodies(
        &self,
        id: HyUuid,
    ) -> Result<Option<request_log_bodies::Model>, RequestLogServiceError> {
        Ok(RequestLogRepo::find_bodies(self.db, id).await?)
    }

    /// Append a chunk to the raw request body of log `id`.
    pub async fn append_request_body(
        &self,
        id: HyUuid,
        chunk: String,
    ) -> Result<u64, RequestLogServiceError> {
        Ok(RequestLogRepo::append_request_body(self.db, id, chunk).await?)
    }

    /// Append a chunk to the raw response body of log `id`.
    pub async fn append_response_body(
        &self,
        id: HyUuid,
        chunk: String,
    ) -> Result<u64, RequestLogServiceError> {
        Ok(RequestLogRepo::append_response_body(self.db, id, chunk).await?)
    }

    /// Mark log `id` as outputting, recording response metadata and time to
    /// first token.
    pub async fn start_output(
        &self,
        id: HyUuid,
        status_code: Option<i32>,
        error: Option<String>,
        stream: bool,
        ttft_ms: i32,
    ) -> Result<(), RequestLogServiceError> {
        Ok(RequestLogRepo::start_output(self.db, id, status_code, error, stream, ttft_ms).await?)
    }

    /// Mark log `id` as sent once the request body was consumed, recording the
    /// queue and send phases.
    pub async fn mark_sent(
        &self,
        id: HyUuid,
        queue_ms: i32,
        send_ms: i32,
    ) -> Result<(), RequestLogServiceError> {
        Ok(RequestLogRepo::mark_sent(self.db, id, queue_ms, send_ms).await?)
    }

    /// Mark log `id` as completed with response metadata and phase timings.
    pub async fn finish_attempt(
        &self,
        id: HyUuid,
        status_code: Option<i32>,
        error: Option<String>,
        stream: bool,
        timings: AttemptTimings,
    ) -> Result<(), RequestLogServiceError> {
        Ok(
            RequestLogRepo::finish_attempt(self.db, id, status_code, error, stream, timings)
                .await?,
        )
    }

    /// List root request logs, newest first, one page at a time, together with
    /// their retry chains.
    pub async fn list(
        &self,
        filter: RequestLogListQuery,
        time: TimeParam,
        page: PaginationParam,
    ) -> Result<(Vec<RequestLogChain>, u64), RequestLogServiceError> {
        let cond = Condition::new_all()
            .add_option(Some(request_logs::Column::ParentId.is_null()))
            .add_option(
                filter
                    .virtual_key_id
                    .map(|id| request_logs::Column::VirtualKeyId.eq(id)),
            )
            .add_option(
                filter
                    .upstream_llm_id
                    .map(|id| request_logs::Column::UpstreamLlmId.eq(id)),
            )
            .add_option(
                filter
                    .router_policy_id
                    .map(|id| request_logs::Column::RouterPolicyId.eq(id)),
            )
            .add_option(
                filter
                    .status
                    .map(|status| request_logs::Column::Status.eq(status)),
            )
            .add_option(
                filter
                    .model
                    .map(|model| request_logs::Column::Model.eq(model)),
            )
            .add_time::<request_logs::Column>(&time)
            .add_sort(request_logs::Column::CreatedAt.into_expr(), Order::Desc)
            .add_page(page);
        let (roots, total) = RequestLogRepo::find(self.db, cond).await?;
        let mut chains = self.descendants(&roots).await?;
        Ok((
            roots
                .into_iter()
                .map(|root| RequestLogChain {
                    chain: chains.remove(&root.id).unwrap_or_default(),
                    root,
                })
                .collect(),
            total,
        ))
    }

    /// Fetch every descendant of `roots`, grouped by root id and ordered from
    /// oldest to newest.
    async fn descendants(
        &self,
        roots: &[request_logs::Model],
    ) -> Result<HashMap<HyUuid, Vec<request_logs::Model>>, RequestLogServiceError> {
        let mut chains: HashMap<HyUuid, Vec<request_logs::Model>> =
            roots.iter().map(|root| (root.id, Vec::new())).collect();
        let mut root_of: HashMap<HyUuid, HyUuid> =
            roots.iter().map(|root| (root.id, root.id)).collect();
        let mut visited: HashSet<HyUuid> = roots.iter().map(|root| root.id).collect();
        let mut current: Vec<HyUuid> = roots.iter().map(|root| root.id).collect();
        while !current.is_empty() {
            let rows = request_logs::Entity::find()
                .filter(request_logs::Column::ParentId.is_in(current.iter().copied()))
                .all(self.db)
                .await
                .map_err(anyhow::Error::from)?;
            let mut next = Vec::new();
            for row in rows {
                let Some(parent) = row.parent_id else {
                    continue;
                };
                let Some(&root) = root_of.get(&parent) else {
                    continue;
                };
                if !visited.insert(row.id) {
                    // Broken data formed a cycle; stop expanding it.
                    continue;
                }
                root_of.insert(row.id, root);
                next.push(row.id);
                if let Some(chain) = chains.get_mut(&root) {
                    chain.push(row);
                }
            }
            current = next;
        }
        for chain in chains.values_mut() {
            chain.sort_by_key(|row| row.created_at);
        }
        Ok(chains)
    }

    /// Get request log `id`.
    pub async fn get(&self, id: HyUuid) -> Result<request_logs::Model, RequestLogServiceError> {
        RequestLogRepo::find_by_id(self.db, &id)
            .await?
            .ok_or(RequestLogServiceError::NotFound)
    }

    /// Delete root request logs created before `before`, or every root when it
    /// is `None`; retries are removed by the database cascade. Return the
    /// number of deleted root rows.
    pub async fn delete_all(
        &self,
        before: Option<DateTime<Utc>>,
    ) -> Result<u64, RequestLogServiceError> {
        Ok(RequestLogRepo::delete_all(self.db, before).await?)
    }
}
