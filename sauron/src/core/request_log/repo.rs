use actix_cloud::{
    anyhow::{self, Result},
    chrono::{DateTime, Utc},
};
use actix_cloud_extra::{HyUuid, macros::default_repo};
use sea_orm::{ActiveValue::Set, prelude::*, sea_query::Expr};

use crate::core::{
    entity::{request_log_bodies, request_logs},
    request_log::{AttemptTimings, NewRequestLog},
};

pub(super) struct RequestLogRepo;

impl From<NewRequestLog> for request_logs::ActiveModel {
    fn from(log: NewRequestLog) -> Self {
        Self {
            id: Set(log.id),
            parent_id: Set(log.parent_id),
            virtual_key_id: Set(log.virtual_key_id),
            virtual_key_name: Set(log.virtual_key_name),
            session_id: Set(log.session_id),
            method: Set(log.method),
            path: Set(log.path),
            request_params: Set(log.request_params),
            model: Set(log.model),
            upstream_model: Set(log.upstream_model),
            provider: Set(log.provider),
            router_policy_id: Set(log.router_policy_id),
            router_policy_name: Set(log.router_policy_name),
            upstream_llm_id: Set(log.upstream_llm_id),
            upstream_llm_name: Set(log.upstream_llm_name),
            status: Set(log.status),
            status_code: Set(log.status_code),
            error: Set(log.error),
            parse_ms: Set(Some(log.timings.parse_ms)),
            queue_ms: Set(Some(log.timings.queue_ms)),
            send_ms: Set(Some(log.timings.send_ms)),
            ttft_ms: Set(Some(log.timings.ttft_ms)),
            output_ms: Set(Some(log.timings.output_ms)),
            total_ms: Set(Some(log.timings.total_ms())),
            client_ip: Set(log.client_ip),
            user_agent: Set(log.user_agent),
            ..Default::default()
        }
    }
}

#[default_repo(request_logs)]
impl RequestLogRepo {
    /// Insert a new request log entry.
    pub async fn create<C>(db: &C, log: NewRequestLog) -> Result<request_logs::Model>
    where
        C: ConnectionTrait,
    {
        Ok(request_logs::ActiveModel::from(log).insert(db).await?)
    }

    /// Insert a new queued attempt log entry. `total_ms` stays unset until the
    /// attempt completes.
    pub async fn create_attempt<C>(db: &C, log: NewRequestLog) -> Result<request_logs::Model>
    where
        C: ConnectionTrait,
    {
        let mut log = request_logs::ActiveModel::from(log);
        log.total_ms = Set(None);
        Ok(log.insert(db).await?)
    }

    /// Insert the empty raw body row of log `request_log_id`.
    pub async fn create_bodies<C>(
        db: &C,
        request_log_id: HyUuid,
    ) -> Result<request_log_bodies::Model>
    where
        C: ConnectionTrait,
    {
        Ok(request_log_bodies::ActiveModel {
            request_log_id: Set(request_log_id),
            ..Default::default()
        }
        .insert(db)
        .await?)
    }

    /// Find the raw body row of log `request_log_id`.
    pub async fn find_bodies<C>(
        db: &C,
        request_log_id: HyUuid,
    ) -> Result<Option<request_log_bodies::Model>>
    where
        C: ConnectionTrait,
    {
        request_log_bodies::Entity::find()
            .filter(request_log_bodies::Column::RequestLogId.eq(request_log_id))
            .one(db)
            .await
            .map_err(Into::into)
    }

    /// Append `chunk` to the raw request body of log `id`, returning the
    /// number of updated rows.
    pub async fn append_request_body<C>(db: &C, id: HyUuid, chunk: String) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        Self::append_body(
            db,
            id,
            request_log_bodies::Column::RequestBody,
            "COALESCE(request_body, '') || $1",
            chunk,
        )
        .await
    }

    /// Append `chunk` to the raw response body of log `id`, returning the
    /// number of updated rows.
    pub async fn append_response_body<C>(db: &C, id: HyUuid, chunk: String) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        Self::append_body(
            db,
            id,
            request_log_bodies::Column::ResponseBody,
            "COALESCE(response_body, '') || $1",
            chunk,
        )
        .await
    }

    /// Append `chunk` to `column` of the body row of log `id`.
    ///
    /// `updated_at` records the time of the last append.
    async fn append_body<C>(
        db: &C,
        id: HyUuid,
        column: request_log_bodies::Column,
        sql: &'static str,
        chunk: String,
    ) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        Ok(request_log_bodies::Entity::update_many()
            .col_expr(column, Expr::cust_with_values(sql, [chunk]))
            .col_expr(
                request_log_bodies::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(request_log_bodies::Column::RequestLogId.eq(id))
            .exec(db)
            .await?
            .rows_affected)
    }

    /// Mark log `id` as outputting, recording the response metadata and time to
    /// first token.
    pub async fn start_output<C>(
        db: &C,
        id: HyUuid,
        status_code: Option<i32>,
        error: Option<String>,
        stream: bool,
        ttft_ms: i32,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Outputting),
            status_code: Set(status_code),
            error: Set(error),
            stream: Set(stream),
            ttft_ms: Set(Some(ttft_ms)),
            ..Default::default()
        }
        .update(db)
        .await?;
        Ok(())
    }

    /// Mark log `id` as sent once the request body was consumed, recording the
    /// queue and send phases.
    pub async fn mark_sent<C>(db: &C, id: HyUuid, queue_ms: i32, send_ms: i32) -> Result<()>
    where
        C: ConnectionTrait,
    {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Sent),
            queue_ms: Set(Some(queue_ms)),
            send_ms: Set(Some(send_ms)),
            ..Default::default()
        }
        .update(db)
        .await?;
        Ok(())
    }

    /// Mark log `id` as completed with response metadata and all phase
    /// timings.
    pub async fn finish_attempt<C>(
        db: &C,
        id: HyUuid,
        status_code: Option<i32>,
        error: Option<String>,
        stream: bool,
        timings: AttemptTimings,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Completed),
            status_code: Set(status_code),
            error: Set(error),
            stream: Set(stream),
            parse_ms: Set(Some(timings.parse_ms)),
            queue_ms: Set(Some(timings.queue_ms)),
            send_ms: Set(Some(timings.send_ms)),
            ttft_ms: Set(Some(timings.ttft_ms)),
            output_ms: Set(Some(timings.output_ms)),
            total_ms: Set(Some(timings.total_ms())),
            ..Default::default()
        }
        .update(db)
        .await?;
        Ok(())
    }

    /// Delete root request logs created before `before`, or every root when it
    /// is `None`; retries are removed by the `ON DELETE CASCADE` foreign key.
    /// Return the number of deleted root rows.
    pub async fn delete_all<C>(db: &C, before: Option<DateTime<Utc>>) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        let mut query =
            request_logs::Entity::delete_many().filter(request_logs::Column::ParentId.is_null());
        if let Some(before) = before {
            query = query.filter(request_logs::Column::CreatedAt.lt(before));
        }
        Ok(query.exec(db).await?.rows_affected)
    }
}
