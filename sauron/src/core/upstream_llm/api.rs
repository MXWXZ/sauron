use std::sync::Arc;

use actix_cloud::{
    actix_web::web::{Data, Path},
    chrono::Utc,
    memorydb::MemoryDB,
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::{info, warn},
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam},
};
use actix_web_validator::{Json, QsQuery, Query};
use futures_util::future::join_all;
use sea_orm::TransactionTrait;

use crate::{
    SauronResponse,
    api::Sauron,
    core::{
        billing,
        entity::upstream_llms,
        route_cache,
        upstream_health::{self, UpstreamHealth},
        upstream_limit,
        upstream_llm::{
            UpstreamLlmBatchCreateReqData, UpstreamLlmBatchCreateRespData,
            UpstreamLlmBatchDeleteReqData, UpstreamLlmBatchResult, UpstreamLlmBatchUpdateReqData,
            UpstreamLlmBatchUpdateRespData, UpstreamLlmCreateReqData, UpstreamLlmListQuery,
            UpstreamLlmListRespData, UpstreamLlmRespData, UpstreamLlmSchemaReqData,
            UpstreamLlmSchemaRespData, UpstreamLlmTestReqData, UpstreamLlmUpdateReqData,
            schema::fetch_models,
            service::{UpstreamLlmService, UpstreamLlmServiceError},
        },
    },
    finish, finish_created, finish_data,
};

/// Map an upstream LLM service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: UpstreamLlmServiceError) -> RspResult<JsonResponse> {
    match err {
        UpstreamLlmServiceError::NotFound => Ok(JsonResponse::not_found()),
        UpstreamLlmServiceError::NameExists => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmNameExists))
        }
        UpstreamLlmServiceError::InvalidEndpoints(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmInvalidEndpoints).json(reason))
        }
        UpstreamLlmServiceError::InvalidBase(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmInvalidBase).json(reason))
        }
        UpstreamLlmServiceError::InvalidBatch(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmBatchInvalid).json(reason))
        }
        UpstreamLlmServiceError::ModelNotDeclared(model) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmModelNotDeclared).json(model))
        }
        UpstreamLlmServiceError::SchemaFailed(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamLlmSchemaFailed).json(reason))
        }
        UpstreamLlmServiceError::Other(err) => Err(err.into()),
    }
}

/// Reset the cache-only breaker state of `id`.
///
/// A cache failure is logged and degrades to the current cached value.
async fn reset_health(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> UpstreamHealth {
    match upstream_health::reset(memorydb, id).await {
        Ok(()) => UpstreamHealth::default(),
        Err(err) => {
            warn!(id = %id, error = %err, "failed to reset upstream health state");
            upstream_health::get(memorydb, id).await
        }
    }
}

/// Clear the cache-only breaker state of every id, logging failures.
async fn reset_health_many(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) {
    if let Err(err) = upstream_health::reset_many(memorydb, ids).await {
        warn!(error = %err, "failed to clear upstream health state");
    }
}

/// Clear the cache-only quota cooldown of `id`, logging failures.
async fn clear_limit(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) {
    if let Err(err) = upstream_limit::clear(memorydb, id).await {
        warn!(id = %id, error = %err, "failed to clear upstream quota cooldown");
    }
}

/// Clear the cache-only quota cooldown of every id, logging failures.
async fn clear_limit_many(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) {
    if let Err(err) = upstream_limit::clear_many(memorydb, ids).await {
        warn!(error = %err, "failed to clear upstream quota cooldown");
    }
}

/// Rebuild the current usage of `upstream` after its quota changed.
async fn backfill_usage(db: &sea_orm::DatabaseConnection, upstream: &upstream_llms::Model) {
    if upstream.quota.daily.is_none() && upstream.quota.monthly.is_none() {
        return;
    }
    if let Err(err) = billing::backfill_upstream(db, upstream, Utc::now()).await {
        warn!(
            upstream = %upstream.name,
            error = %err,
            "failed to backfill upstream usage"
        );
    }
}

pub async fn get_upstream_llms(
    pagination: Query<PaginationParam>,
    filter: QsQuery<UpstreamLlmListQuery>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (data, total) = UpstreamLlmService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    let now = Utc::now();
    let usages = billing::upstream_quota_usage_many(&sauron.db.conn, &data, now).await?;
    let loads = match sauron.scheduler.stats().await {
        Ok(loads) => loads,
        Err(err) => {
            warn!(error = %err, "failed to read scheduler load for upstream LLMs");
            Default::default()
        }
    };
    let memorydb = global.memorydb.clone();
    let items = join_all(data.into_iter().zip(usages).map(|(upstream, usage)| {
        let in_flight = loads
            .get(&upstream.id)
            .map_or(0, |load| i64::from(load.in_flight));
        let memorydb = memorydb.clone();
        async move {
            let (health, limit) = actix_cloud::tokio::join!(
                upstream_health::get(&memorydb, upstream.id),
                upstream_limit::get(&memorydb, upstream.id),
            );
            UpstreamLlmListRespData::new(upstream, health, limit, usage, in_flight)
        }
    }))
    .await;
    finish_data!(PageData::new((items, total)));
}

pub async fn get_upstream_llm(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).get(*path).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    let now = Utc::now();
    let (health, limit, usage) = actix_cloud::tokio::join!(
        upstream_health::get(&global.memorydb, upstream.id),
        upstream_limit::get(&global.memorydb, upstream.id),
        billing::upstream_quota_usage(&sauron.db.conn, &upstream, now),
    );
    finish_data!(UpstreamLlmRespData::new(upstream, health, limit, usage?));
}

pub async fn create_upstream_llm(
    data: Json<UpstreamLlmCreateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).create(data).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_llm_names(&global.memorydb, std::slice::from_ref(&upstream.name))
        .await?;
    info!(
        id = %upstream.id,
        name = %upstream.name,
        endpoints = ?upstream.endpoints,
        "create upstream LLM"
    );
    let location = format!("/api/upstream-llms/{}", upstream.id);
    let usage = billing::upstream_empty_quota_usage(&upstream.quota, Utc::now());
    finish_created!(
        location,
        UpstreamLlmRespData::new(
            upstream,
            UpstreamHealth::default(),
            upstream_limit::LimitState::default(),
            usage,
        )
    );
}

pub async fn batch_create_upstream_llms(
    data: Json<UpstreamLlmBatchCreateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let created = match UpstreamLlmService::new(&sauron.db.conn)
        .create_many(data.template, data.items)
        .await
    {
        Ok(created) => created,
        Err(err) => return error_response(err),
    };
    let names: Vec<String> = created
        .iter()
        .map(|upstream| upstream.name.clone())
        .collect();
    route_cache::invalidate_llm_names(&global.memorydb, &names).await?;
    info!(count = created.len(), names = ?names, "batch create upstream LLMs");
    let created = created
        .into_iter()
        .map(UpstreamLlmBatchResult::from)
        .collect();
    finish_created!(
        "/api/upstream-llms",
        UpstreamLlmBatchCreateRespData { created }
    );
}

pub async fn batch_update_upstream_llms(
    data: Json<UpstreamLlmBatchUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let quota_changed = data.patch.config.quota.is_some();
    let updated = match UpstreamLlmService::new(&sauron.db.conn)
        .update_many(&data.ids, data.patch)
        .await
    {
        Ok(updated) => updated,
        Err(err) => return error_response(err),
    };
    let (ids, names): (Vec<HyUuid>, Vec<String>) = updated
        .iter()
        .map(|upstream| (upstream.id, upstream.name.clone()))
        .unzip();
    let (invalidate, _, _) = actix_cloud::tokio::join!(
        route_cache::invalidate_llms(&global.memorydb, &ids, &names),
        reset_health_many(&global.memorydb, &ids),
        clear_limit_many(&global.memorydb, &ids),
    );
    invalidate?;
    if quota_changed {
        join_all(
            updated
                .iter()
                .map(|upstream| backfill_usage(&sauron.db.conn, upstream)),
        )
        .await;
    }
    info!(count = updated.len(), names = ?names, "batch update upstream LLMs");
    finish_data!(UpstreamLlmBatchUpdateRespData {
        updated: updated.len()
    });
}

pub async fn update_upstream_llm(
    path: Path<HyUuid>,
    data: Json<UpstreamLlmUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let reset_state = !data.is_noop();
    let quota_changed = data.config.quota.is_some();
    let service = UpstreamLlmService::new(&sauron.db.conn);
    let old_name = if data.name.is_some() {
        match service.get(*path).await {
            Ok(upstream) => Some(upstream.name),
            Err(e) => return error_response(e),
        }
    } else {
        None
    };
    let upstream = match service.update(*path, data).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    let names = match old_name {
        Some(old_name) => vec![old_name, upstream.name.clone()],
        None => vec![upstream.name.clone()],
    };
    route_cache::invalidate_llms(&global.memorydb, &[upstream.id], &names).await?;
    let health = if reset_state {
        clear_limit(&global.memorydb, upstream.id).await;
        if quota_changed {
            backfill_usage(&sauron.db.conn, &upstream).await;
        }
        reset_health(&global.memorydb, upstream.id).await
    } else {
        upstream_health::get(&global.memorydb, upstream.id).await
    };
    let now = Utc::now();
    let (limit, usage) = actix_cloud::tokio::join!(
        upstream_limit::get(&global.memorydb, upstream.id),
        billing::upstream_quota_usage(&sauron.db.conn, &upstream, now),
    );
    info!(
        id = %upstream.id,
        name = %upstream.name,
        enable = upstream.enable,
        "update upstream LLM"
    );
    finish_data!(UpstreamLlmRespData::new(upstream, health, limit, usage?));
}

pub async fn test_upstream_llm(
    path: Path<HyUuid>,
    data: Json<UpstreamLlmTestReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (upstream, results) = match UpstreamLlmService::new(&sauron.db.conn)
        .test(*path, data.into_inner().model)
        .await
    {
        Ok(outcome) => outcome,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_llms(
        &global.memorydb,
        std::slice::from_ref(&upstream.id),
        std::slice::from_ref(&upstream.name),
    )
    .await?;
    if upstream.last_error.is_none() {
        reset_health(&global.memorydb, upstream.id).await;
    }
    info!(
        id = %upstream.id,
        name = %upstream.name,
        endpoints = ?upstream.endpoints,
        last_error = ?upstream.last_error,
        "test upstream LLM"
    );
    if upstream.last_error.is_some() {
        finish!(JsonResponse::new(SauronResponse::UpstreamLlmTestFailed).json(results))
    } else {
        finish_data!(results)
    }
}

pub async fn reset_upstream_llm_usage(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).get(*path).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    let now = Utc::now();
    let tx = sauron.db.conn.begin().await?;
    billing::reset_upstream_usage(&tx, &upstream, now).await?;
    tx.commit().await?;
    clear_limit(&global.memorydb, upstream.id).await;
    let (health, limit, usage) = actix_cloud::tokio::join!(
        upstream_health::get(&global.memorydb, upstream.id),
        upstream_limit::get(&global.memorydb, upstream.id),
        billing::upstream_quota_usage(&sauron.db.conn, &upstream, now),
    );
    info!(
        id = %upstream.id,
        name = %upstream.name,
        "reset upstream LLM usage"
    );
    finish_data!(UpstreamLlmRespData::new(upstream, health, limit, usage?));
}

pub async fn batch_delete_upstream_llms(
    data: Json<UpstreamLlmBatchDeleteReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let upstreams = UpstreamLlmService::new(&sauron.db.conn)
        .delete_many(&data.ids)
        .await?;
    let (ids, names): (Vec<_>, Vec<_>) = upstreams
        .iter()
        .map(|upstream| (upstream.id, upstream.name.clone()))
        .unzip();
    route_cache::invalidate_llms(&global.memorydb, &ids, &names).await?;
    reset_health_many(&global.memorydb, &ids).await;
    clear_limit_many(&global.memorydb, &ids).await;
    if let Err(err) = billing::delete_upstream_usage_many(&sauron.db.conn, &ids).await {
        warn!(error = %err, "failed to delete upstream usage");
    }
    info!(count = upstreams.len(), "batch delete upstream LLMs");
    finish!(JsonResponse::no_content())
}

pub async fn get_upstream_llm_schema(
    data: Json<UpstreamLlmSchemaReqData>,
) -> RspResult<JsonResponse> {
    let model_schema = match fetch_models(data.into_inner()).await {
        Ok(model_schema) => model_schema,
        Err(e) => return error_response(e),
    };
    info!(count = model_schema.0.len(), "fetch upstream LLM schema");
    finish_data!(UpstreamLlmSchemaRespData { model_schema });
}

pub async fn delete_upstream_llm(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).delete(*path).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_llms(
        &global.memorydb,
        &[upstream.id],
        std::slice::from_ref(&upstream.name),
    )
    .await?;
    reset_health(&global.memorydb, upstream.id).await;
    clear_limit(&global.memorydb, upstream.id).await;
    if let Err(err) = billing::delete_upstream_usage(&sauron.db.conn, upstream.id).await {
        warn!(id = %upstream.id, error = %err, "failed to delete upstream usage");
    }
    info!(id = %upstream.id, name = %upstream.name, "delete upstream LLM");
    finish!(JsonResponse::no_content())
}
