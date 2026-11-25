use std::sync::Arc;

use actix_cloud::{
    actix_web::web::{Data, Path},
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

use crate::{
    SauronResponse,
    api::Sauron,
    core::{
        route_cache,
        upstream_health::{self, UpstreamHealth},
        upstream_llm::{
            UpstreamLlmBatchDeleteReqData, UpstreamLlmCreateReqData, UpstreamLlmListQuery,
            UpstreamLlmListRespData, UpstreamLlmRespData, UpstreamLlmTestReqData,
            UpstreamLlmUpdateReqData,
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

pub async fn get_upstream_llms(
    pagination: Query<PaginationParam>,
    filter: QsQuery<UpstreamLlmListQuery>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (data, total) = UpstreamLlmService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    let health = join_all(
        data.iter()
            .map(|upstream| upstream_health::get(&global.memorydb, upstream.id)),
    )
    .await;
    finish_data!(PageData::new((
        data.into_iter()
            .zip(health)
            .map(|(upstream, health)| UpstreamLlmListRespData::new(upstream, health))
            .collect::<Vec<_>>(),
        total
    )));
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
    let health = upstream_health::get(&global.memorydb, upstream.id).await;
    finish_data!(UpstreamLlmRespData::new(upstream, health));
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
    finish_created!(
        location,
        UpstreamLlmRespData::new(upstream, UpstreamHealth::default())
    );
}

pub async fn update_upstream_llm(
    path: Path<HyUuid>,
    data: Json<UpstreamLlmUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let reset_state = !data.is_noop();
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
        reset_health(&global.memorydb, upstream.id).await
    } else {
        upstream_health::get(&global.memorydb, upstream.id).await
    };
    info!(
        id = %upstream.id,
        name = %upstream.name,
        enable = upstream.enable,
        "update upstream LLM"
    );
    finish_data!(UpstreamLlmRespData::new(upstream, health));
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
    info!(count = upstreams.len(), "batch delete upstream LLMs");
    finish!(JsonResponse::no_content())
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
    info!(id = %upstream.id, name = %upstream.name, "delete upstream LLM");
    finish!(JsonResponse::no_content())
}
