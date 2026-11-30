use std::{sync::Arc, time::Duration};

use actix_cloud::{memorydb::MemoryDB, tracing::warn};
use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::NotSet,
    ColumnTrait, Condition, DbErr, IntoActiveModel, QueryFilter, QueryOrder, QuerySelect,
    prelude::*,
    sea_query::{Expr, ExprTrait, NullOrdering, OnConflict, Order},
};

use crate::core::{
    cache,
    entity::{request_logs, upstream_llms::Endpoint},
    ilike_term,
    request_log::{RequestLogListQuery, RequestLogSort},
};

/// Prefix of cached request log keys.
const CACHE_PREFIX: &str = "request-log:";
/// Maximum ids per `IN` query, below PostgreSQL's bind parameter limit.
const ID_CHUNK: usize = 1000;

/// Memory db key of cached request log `id`.
fn cache_key(id: HyUuid) -> String {
    format!("{CACHE_PREFIX}{id}")
}

pub(super) struct RequestLogRepo;

#[default_repo(request_logs)]
impl RequestLogRepo {
    pub async fn cache_get(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<request_logs::Model>> {
        cache::get_json(memorydb, &cache_key(id)).await
    }

    pub async fn cache_set(
        memorydb: &Arc<dyn MemoryDB>,
        model: &request_logs::Model,
    ) -> Result<()> {
        cache::set_json(memorydb, &cache_key(model.id), model).await
    }

    pub async fn cache_set_ex(
        memorydb: &Arc<dyn MemoryDB>,
        model: &request_logs::Model,
        ttl: &Duration,
    ) -> Result<()> {
        cache::set_json_ex(memorydb, &cache_key(model.id), model, ttl).await
    }

    pub async fn cache_delete(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<()> {
        cache::delete(memorydb, &cache_key(id)).await
    }

    /// Load every cached request log, skipping entries that cannot be read or
    /// parsed.
    pub async fn cache_list(memorydb: &Arc<dyn MemoryDB>) -> Result<Vec<request_logs::Model>> {
        let keys = memorydb.keys(&format!("{CACHE_PREFIX}*")).await?;
        let mut models = Vec::with_capacity(keys.len());
        for key in keys {
            match memorydb.get(&key).await {
                Ok(Some(value)) => match serde_json::from_str(&value) {
                    Ok(model) => models.push(model),
                    Err(err) => {
                        warn!(key = %key, error = %err, "drop invalid cached request log");
                        let _ = memorydb.del(&key).await;
                    }
                },
                Ok(None) => {}
                Err(err) => warn!(key = %key, error = %err, "skip unreadable cached request log"),
            }
        }
        Ok(models)
    }

    /// Insert `model` exactly as built, without regenerating its timestamps.
    pub async fn insert<C>(db: &C, model: &request_logs::Model) -> Result<()>
    where
        C: ConnectionTrait,
    {
        request_logs::Entity::insert(Self::active_model(model))
            .exec(db)
            .await?;
        Ok(())
    }

    /// Insert `model`, or refresh the given columns when a row with the same
    /// id already exists.
    pub async fn upsert<C>(
        db: &C,
        model: &request_logs::Model,
        update: &[request_logs::Column],
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        request_logs::Entity::insert(Self::active_model(model))
            .on_conflict(
                OnConflict::column(request_logs::Column::Id)
                    .update_columns(update.iter().copied())
                    .to_owned(),
            )
            .exec(db)
            .await?;
        Ok(())
    }

    /// Build an ActiveModel from `model`, omitting the database-generated
    /// `total_tokens` and `total_ms` columns.
    fn active_model(model: &request_logs::Model) -> request_logs::ActiveModel {
        let mut active = model.clone().into_active_model();
        active.total_tokens = NotSet;
        active.total_ms = NotSet;
        active
    }

    pub async fn update_active<C>(db: &C, active: request_logs::ActiveModel) -> Result<bool>
    where
        C: ConnectionTrait,
    {
        match active.update(db).await {
            Ok(_) => Ok(true),
            Err(DbErr::RecordNotUpdated) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn find_ids<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<HyUuid>>
    where
        C: ConnectionTrait,
    {
        let mut found = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(ID_CHUNK) {
            found.extend(
                request_logs::Entity::find()
                    .select_only()
                    .column(request_logs::Column::Id)
                    .filter(request_logs::Column::Id.is_in(chunk.iter().copied()))
                    .into_tuple::<HyUuid>()
                    .all(db)
                    .await?,
            );
        }
        Ok(found)
    }

    /// List matching root request logs in the requested order, starting at
    /// `offset`.
    pub async fn find_roots<C>(
        db: &C,
        offset: u64,
        limit: u64,
        filter: &RequestLogListQuery,
    ) -> Result<Vec<request_logs::Model>>
    where
        C: ConnectionTrait,
    {
        let query = request_logs::Entity::find().filter(root_condition(filter));
        let query = match filter.sort() {
            RequestLogSort::CreatedAtAsc => query
                .order_by_asc(request_logs::Column::CreatedAt)
                .order_by_asc(request_logs::Column::Id),
            RequestLogSort::CreatedAtDesc => query
                .order_by_desc(request_logs::Column::CreatedAt)
                .order_by_desc(request_logs::Column::Id),
            RequestLogSort::TotalMsAsc => query
                .order_by_with_nulls(
                    request_logs::Column::TotalMs,
                    Order::Asc,
                    NullOrdering::Last,
                )
                .order_by_asc(request_logs::Column::CreatedAt)
                .order_by_asc(request_logs::Column::Id),
            RequestLogSort::TotalMsDesc => query
                .order_by_with_nulls(
                    request_logs::Column::TotalMs,
                    Order::Desc,
                    NullOrdering::Last,
                )
                .order_by_desc(request_logs::Column::CreatedAt)
                .order_by_desc(request_logs::Column::Id),
        };
        query
            .offset(offset)
            .limit(limit)
            .all(db)
            .await
            .map_err(Into::into)
    }

    pub async fn count_roots<C>(db: &C, filter: &RequestLogListQuery) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        request_logs::Entity::find()
            .filter(root_condition(filter))
            .count(db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_children<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<request_logs::Model>>
    where
        C: ConnectionTrait,
    {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        request_logs::Entity::find()
            .filter(request_logs::Column::ParentId.is_in(ids.iter().copied()))
            .all(db)
            .await
            .map_err(Into::into)
    }
}

/// Condition matching `column` against the string ids of `endpoints`.
fn endpoint_condition(column: request_logs::Column, endpoints: &[Endpoint]) -> Condition {
    let endpoints: Vec<String> = endpoints
        .iter()
        .map(|endpoint| endpoint.as_str().to_owned())
        .collect();
    Condition::all().add(column.is_in(endpoints))
}

/// Build the filter condition shared by root counting and listing.
fn root_condition(filter: &RequestLogListQuery) -> Condition {
    let mut cond = Condition::all().add(request_logs::Column::ParentId.is_null());
    if let Some(statuses) = &filter.status {
        cond = cond.add(request_logs::Column::Status.is_in(statuses.iter().copied()));
    }
    if let Some(from) = filter.from {
        cond = cond.add(request_logs::Column::CreatedAt.gte(from));
    }
    if let Some(to) = filter.to {
        cond = cond.add(request_logs::Column::CreatedAt.lt(to));
    }
    if let Some(expected) = filter.error {
        cond = cond.add(if expected {
            request_logs::Column::Error.is_not_null()
        } else {
            request_logs::Column::Error.is_null()
        });
    }
    if let Some(expected) = filter.converted {
        let request = Expr::col(request_logs::Column::RequestEndpoint);
        let upstream = Expr::col(request_logs::Column::UpstreamEndpoint);
        cond = cond.add(if expected {
            Condition::all()
                .add(request_logs::Column::RequestEndpoint.is_not_null())
                .add(request_logs::Column::UpstreamEndpoint.is_not_null())
                .add(request.ne(upstream))
        } else {
            Condition::any()
                .add(request_logs::Column::RequestEndpoint.is_null())
                .add(request_logs::Column::UpstreamEndpoint.is_null())
                .add(request.eq(upstream))
        });
    }
    if let Some(expected) = filter.losses {
        cond = cond.add(if expected {
            request_logs::Column::Losses.is_not_null()
        } else {
            request_logs::Column::Losses.is_null()
        });
    }
    if let Some(models) = &filter.model {
        cond = cond.add(request_logs::Column::Model.is_in(models.iter().cloned()));
    }
    if let Some(id) = filter.virtual_key_id {
        cond = cond.add(request_logs::Column::VirtualKeyId.eq(id));
    }
    if let Some(id) = filter.upstream_llm_id {
        cond = cond.add(request_logs::Column::UpstreamLlmId.eq(id));
    }
    if let Some(id) = filter.router_policy_id {
        cond = cond.add(request_logs::Column::RouterPolicyId.eq(id));
    }
    if let Some(endpoints) = &filter.request_endpoint {
        cond = cond.add(endpoint_condition(
            request_logs::Column::RequestEndpoint,
            endpoints,
        ));
    }
    if let Some(endpoints) = &filter.upstream_endpoint {
        cond = cond.add(endpoint_condition(
            request_logs::Column::UpstreamEndpoint,
            endpoints,
        ));
    }
    if let Some(codes) = &filter.status_code {
        cond = cond.add(request_logs::Column::StatusCode.is_in(codes.iter().copied()));
    }
    if let Some(session_id) = &filter.session_id {
        cond = cond.add(ilike_term(&request_logs::Column::SessionId, session_id));
    }
    if let Some(client_ip) = &filter.client_ip {
        cond = cond.add(ilike_term(&request_logs::Column::ClientIp, client_ip));
    }
    cond
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    use actix_cloud::{
        memorydb::{MemoryDB, default::DefaultBackend},
        tokio,
    };
    use anyhow::Result;
    use sea_orm::{ActiveValue::Set, DbBackend, MockDatabase, MockRow};

    use super::*;
    use crate::core::{
        entity::request_logs::RequestParams,
        request_log::test_support::{at, count_row, id_row, uid},
    };

    fn model(id: u32, parent: Option<u32>, secs: i64) -> request_logs::Model {
        request_logs::Model {
            id: uid(id),
            parent_id: parent.map(uid),
            virtual_key_id: uid(9_999),
            virtual_key_name: "vk".into(),
            method: "POST".into(),
            path: "/anthropic/v1/messages".into(),
            request_params: Some(RequestParams(BTreeMap::from([(
                "stream".into(),
                "true".into(),
            )]))),
            created_at: at(secs),
            updated_at: at(secs),
            ..Default::default()
        }
    }

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    async fn cached(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<request_logs::Model>> {
        RequestLogRepo::cache_get(memorydb, id).await
    }

    // --- cache layer ---

    #[actix_cloud::tokio::test]
    async fn cache_roundtrip_without_ttl() {
        let memorydb = memory();
        let log = model(1, None, 100);

        RequestLogRepo::cache_set(&memorydb, &log).await.unwrap();
        assert_eq!(cached(&memorydb, log.id).await.unwrap(), Some(log.clone()));
        // `set` stores the entry with no expiration.
        assert_eq!(memorydb.ttl(&cache_key(log.id)).await.unwrap(), None);

        RequestLogRepo::cache_delete(&memorydb, log.id)
            .await
            .unwrap();
        assert_eq!(cached(&memorydb, log.id).await.unwrap(), None);
        // Deleting an absent entry is a no-op.
        RequestLogRepo::cache_delete(&memorydb, log.id)
            .await
            .unwrap();
    }

    #[actix_cloud::tokio::test]
    async fn cache_set_ex_sets_a_ttl() {
        let memorydb = memory();
        let log = model(1, None, 100);
        let ttl = Duration::from_secs(30);

        RequestLogRepo::cache_set_ex(&memorydb, &log, &ttl)
            .await
            .unwrap();

        assert_eq!(cached(&memorydb, log.id).await.unwrap(), Some(log.clone()));
        let remaining = memorydb
            .ttl(&cache_key(log.id))
            .await
            .unwrap()
            .expect("cached log has a ttl");
        assert!(remaining > Duration::from_secs(29), "{remaining:?}");
        assert!(remaining <= ttl, "{remaining:?}");
    }

    #[actix_cloud::tokio::test]
    async fn cache_set_overwrites_status() {
        let memorydb = memory();
        let mut log = model(1, None, 100);
        RequestLogRepo::cache_set(&memorydb, &log).await.unwrap();

        log.status = request_logs::Status::Sent;
        log.updated_at = at(200);
        RequestLogRepo::cache_set(&memorydb, &log).await.unwrap();

        assert_eq!(cached(&memorydb, log.id).await.unwrap(), Some(log));
    }

    #[actix_cloud::tokio::test]
    async fn cache_set_clears_an_existing_ttl() {
        let memorydb = memory();
        let log = model(1, None, 100);
        assert_eq!(memorydb.ttl(&cache_key(log.id)).await.unwrap(), None);

        memorydb
            .set_ex(&cache_key(log.id), "old", &Duration::from_secs(60))
            .await
            .unwrap();
        assert!(memorydb.ttl(&cache_key(log.id)).await.unwrap().is_some());

        RequestLogRepo::cache_set(&memorydb, &log).await.unwrap();
        assert_eq!(memorydb.ttl(&cache_key(log.id)).await.unwrap(), None);
    }

    #[actix_cloud::tokio::test]
    async fn cache_get_rejects_invalid_json() {
        let memorydb = memory();
        let id = uid(1);
        memorydb.set(&cache_key(id), "{").await.unwrap();
        assert!(cached(&memorydb, id).await.is_err());
    }

    #[actix_cloud::tokio::test]
    async fn cache_list_drops_invalid_entries_and_ignores_unrelated_keys() {
        let memorydb = memory();
        let first = model(1, None, 100);
        let second = model(2, None, 200);
        RequestLogRepo::cache_set(&memorydb, &first).await.unwrap();
        RequestLogRepo::cache_set(&memorydb, &second).await.unwrap();
        memorydb
            .set("request-log:broken", "not json")
            .await
            .unwrap();
        memorydb.set("request-log:wrong", "{}").await.unwrap();
        memorydb.set("unrelated", "value").await.unwrap();

        let mut listed = RequestLogRepo::cache_list(&memorydb).await.unwrap();
        listed.sort_by_key(|model| model.created_at);
        assert_eq!(listed, [first, second]);

        assert_eq!(memorydb.get("request-log:broken").await.unwrap(), None);
        assert_eq!(memorydb.get("request-log:wrong").await.unwrap(), None);
        assert_eq!(
            memorydb.get("unrelated").await.unwrap().as_deref(),
            Some("value")
        );
    }

    #[actix_cloud::tokio::test]
    async fn cache_list_is_empty_without_entries() {
        let memorydb = memory();
        memorydb.set("unrelated", "value").await.unwrap();
        assert!(
            RequestLogRepo::cache_list(&memorydb)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[actix_cloud::tokio::test]
    async fn cache_set_reports_a_full_backend() {
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new().max_bytes(Some(1)));
        assert!(
            RequestLogRepo::cache_set(&memorydb, &model(1, None, 100))
                .await
                .is_err()
        );
    }

    // --- database layer ---

    #[actix_cloud::tokio::test]
    async fn insert_preserves_timestamps_and_skips_generated_column() {
        let log = model(1, None, 100);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![log.clone()]])
            .into_connection();

        RequestLogRepo::insert(&db, &log).await.unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(
            sql.starts_with(r#"INSERT INTO "request_logs""#),
            "unexpected SQL: {sql}"
        );
        assert!(sql.contains(r#""created_at""#), "unexpected SQL: {sql}");
        assert!(!sql.contains("total_tokens"), "unexpected SQL: {sql}");
        assert!(!sql.contains("total_ms"), "unexpected SQL: {sql}");

        // The insert must carry the model's creation time, not the time of the
        // database write.
        let values = transaction_log[0].statements()[0]
            .values
            .as_ref()
            .expect("insert values");
        assert!(
            values.iter().any(
                |value| matches!(value, Value::ChronoDateTimeUtc(Some(ts)) if ts == &log.created_at)
            ),
            "insert does not preserve created_at: {values:?}"
        );
    }

    #[actix_cloud::tokio::test]
    async fn upsert_only_updates_status_and_updated_at_on_conflict() {
        let log = model(1, None, 100);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![log.clone()]])
            .into_connection();

        RequestLogRepo::upsert(
            &db,
            &log,
            &[
                request_logs::Column::Status,
                request_logs::Column::UpdatedAt,
            ],
        )
        .await
        .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 1);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains(r#"ON CONFLICT ("id") DO UPDATE SET"#), "{sql}");
        assert!(sql.contains(r#""status" = "excluded"."status""#), "{sql}");
        assert!(
            sql.contains(r#""updated_at" = "excluded"."updated_at""#),
            "{sql}"
        );
        assert!(!sql.contains("total_tokens"), "unexpected SQL: {sql}");
    }

    #[actix_cloud::tokio::test]
    async fn update_active_reports_whether_the_row_exists() {
        let log = model(1, None, 100);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![log.clone()]])
            .append_query_results([Vec::<request_logs::Model>::new()])
            .into_connection();
        let active = |id: HyUuid| request_logs::ActiveModel {
            id: Set(id),
            status: Set(request_logs::Status::Sent),
            ..Default::default()
        };

        assert!(
            RequestLogRepo::update_active(&db, active(log.id))
                .await
                .unwrap()
        );
        assert!(
            !RequestLogRepo::update_active(&db, active(uid(2)))
                .await
                .unwrap()
        );

        let transaction_log = db.clone().into_transaction_log();
        assert_eq!(transaction_log.len(), 2);
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"UPDATE "request_logs" SET"#), "{sql}");
        assert!(sql.contains(r#""status""#), "{sql}");
        assert!(sql.contains(r#""updated_at""#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn find_ids_returns_only_persisted_ids() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![id_row(uid(1))]])
            .into_connection();

        assert_eq!(
            RequestLogRepo::find_ids(&db, &[uid(1), uid(2)])
                .await
                .unwrap(),
            [uid(1)]
        );
    }

    #[actix_cloud::tokio::test]
    async fn find_ids_skips_the_database_for_empty_input() {
        let db = MockDatabase::new(DbBackend::Postgres).into_connection();
        assert!(RequestLogRepo::find_ids(&db, &[]).await.unwrap().is_empty());
        assert!(db.clone().into_transaction_log().is_empty());
    }

    #[actix_cloud::tokio::test]
    async fn find_ids_chunks_large_inputs() {
        let ids: Vec<HyUuid> = (1..=ID_CHUNK as u32 + 1).map(uid).collect();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<MockRow>::new(), Vec::<MockRow>::new()])
            .into_connection();

        assert!(
            RequestLogRepo::find_ids(&db, &ids)
                .await
                .unwrap()
                .is_empty()
        );
        // One query per chunk of at most ID_CHUNK ids.
        assert_eq!(db.clone().into_transaction_log().len(), 2);
    }

    #[actix_cloud::tokio::test]
    async fn find_roots_orders_and_pages() {
        let newest = model(2, None, 200);
        let older = model(1, None, 100);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![newest.clone(), older.clone()]])
            .into_connection();

        assert_eq!(
            RequestLogRepo::find_roots(&db, 5, 2, &RequestLogListQuery::default())
                .await
                .unwrap(),
            [newest, older]
        );

        let transaction_log = db.clone().into_transaction_log();
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains(r#""parent_id" IS NULL"#), "{sql}");
        assert!(sql.contains("ORDER BY"), "{sql}");
        assert!(sql.contains("DESC"), "{sql}");
        assert!(sql.contains("LIMIT"), "{sql}");
        assert!(sql.contains("OFFSET"), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn find_roots_applies_filters_and_ascending_sort() {
        let log = model(1, None, 100);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![log]])
            .into_connection();
        let filter = RequestLogListQuery {
            status: Some(vec![crate::core::entity::request_logs::Status::Completed]),
            from: actix_cloud::chrono::DateTime::from_timestamp(1, 0),
            to: actix_cloud::chrono::DateTime::from_timestamp(2, 0),
            error: Some(true),
            converted: Some(true),
            losses: Some(true),
            model: Some(vec!["m".into()]),
            virtual_key_id: Some(uid(2)),
            upstream_llm_id: Some(uid(3)),
            router_policy_id: Some(uid(4)),
            request_endpoint: Some(vec![
                crate::core::entity::upstream_llms::Endpoint::AnthropicMessages,
            ]),
            upstream_endpoint: Some(vec![
                crate::core::entity::upstream_llms::Endpoint::OpenAiChatCompletions,
            ]),
            status_code: Some(vec![500]),
            session_id: Some("sid".into()),
            client_ip: Some("1.2.3.4".into()),
            sort: Some("created_at".into()),
        };

        RequestLogRepo::find_roots(&db, 0, 10, &filter)
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains(r#""parent_id" IS NULL"#), "{sql}");
        assert!(sql.contains(r#""status" IN"#), "{sql}");
        assert!(sql.contains(r#""created_at" >= "#), "{sql}");
        assert!(sql.contains(r#""created_at" < "#), "{sql}");
        assert!(sql.contains(r#""error" IS NOT NULL"#), "{sql}");
        assert!(
            sql.contains(r#""request_logs"."request_endpoint" IS NOT NULL"#),
            "{sql}"
        );
        assert!(
            sql.contains(r#""request_endpoint" <> "upstream_endpoint""#),
            "{sql}"
        );
        assert!(sql.contains(r#""losses" IS NOT NULL"#), "{sql}");
        assert!(sql.contains(r#""model" IN"#), "{sql}");
        assert!(sql.contains(r#""virtual_key_id" = "#), "{sql}");
        assert!(sql.contains(r#""upstream_llm_id" = "#), "{sql}");
        assert!(sql.contains(r#""router_policy_id" = "#), "{sql}");
        assert!(sql.contains(r#""request_endpoint" IN"#), "{sql}");
        assert!(sql.contains(r#""upstream_endpoint" IN"#), "{sql}");
        assert!(sql.contains(r#""status_code" IN"#), "{sql}");
        assert!(sql.contains(r#""session_id" ILIKE"#), "{sql}");
        assert!(sql.contains(r#""client_ip" ILIKE"#), "{sql}");
        assert!(
            sql.contains(r#"ORDER BY "request_logs"."created_at" ASC"#),
            "{sql}"
        );
    }

    #[actix_cloud::tokio::test]
    async fn find_roots_orders_by_total_ms_with_nulls_last() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<MockRow>::new()])
            .into_connection();
        let filter = RequestLogListQuery {
            sort: Some("-total_ms".into()),
            ..Default::default()
        };

        RequestLogRepo::find_roots(&db, 0, 10, &filter)
            .await
            .unwrap();

        let transaction_log = db.clone().into_transaction_log();
        let sql = &transaction_log[0].statements()[0].sql;
        assert!(sql.contains(r#""total_ms" DESC NULLS LAST"#), "{sql}");
        assert!(sql.contains(r#""created_at" DESC"#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn count_roots_reads_num_items() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![count_row(7)]])
            .into_connection();
        assert_eq!(
            RequestLogRepo::count_roots(&db, &RequestLogListQuery::default())
                .await
                .unwrap(),
            7
        );
    }

    #[actix_cloud::tokio::test]
    async fn find_children_maps_rows() {
        let child = model(2, Some(1), 50);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![child.clone()]])
            .into_connection();
        assert_eq!(
            RequestLogRepo::find_children(&db, &[uid(1)]).await.unwrap(),
            [child]
        );
    }

    #[actix_cloud::tokio::test]
    async fn find_children_skips_the_database_for_empty_input() {
        let db = MockDatabase::new(DbBackend::Postgres).into_connection();
        assert!(
            RequestLogRepo::find_children(&db, &[])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(db.clone().into_transaction_log().is_empty());
    }
}
