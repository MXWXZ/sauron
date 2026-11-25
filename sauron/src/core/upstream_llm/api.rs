use actix_cloud::{
    actix_web::web::{Data, Path},
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::info,
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam},
};
use actix_web_validator::{Json, QsQuery, Query};

use crate::{
    SauronResponse,
    api::Sauron,
    core::{
        route_cache,
        upstream_llm::{
            UpstreamLlmBatchDeleteReqData, UpstreamLlmCreateReqData, UpstreamLlmListQuery,
            UpstreamLlmListRespData, UpstreamLlmTestReqData, UpstreamLlmUpdateReqData,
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

pub async fn get_upstream_llms(
    pagination: Query<PaginationParam>,
    filter: QsQuery<UpstreamLlmListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = UpstreamLlmService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    finish_data!(PageData::new((
        data.into_iter()
            .map(UpstreamLlmListRespData::from)
            .collect::<Vec<_>>(),
        total
    )));
}

pub async fn get_upstream_llm(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).get(*path).await {
        Ok(upstream) => upstream,
        Err(e) => return error_response(e),
    };
    finish_data!(upstream);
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
    finish_created!(location, upstream);
}

pub async fn update_upstream_llm(
    path: Path<HyUuid>,
    data: Json<UpstreamLlmUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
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
    info!(
        id = %upstream.id,
        name = %upstream.name,
        enable = upstream.enable,
        "update upstream LLM"
    );
    finish_data!(upstream);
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
    info!(id = %upstream.id, name = %upstream.name, "delete upstream LLM");
    finish!(JsonResponse::no_content())
}
