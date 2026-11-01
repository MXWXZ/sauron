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
            UpstreamLlmListRespData, UpstreamLlmRespData, UpstreamLlmTestReqData,
            UpstreamLlmUpdateReqData,
            service::{UpstreamLlmService, UpstreamLlmServiceError},
        },
    },
    finish, finish_created, finish_data, finish_err, finish_ok,
};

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
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
    finish_data!(UpstreamLlmRespData::from(upstream));
}

pub async fn create_upstream_llm(
    data: Json<UpstreamLlmCreateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).create(data).await {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NameExists) => {
            finish_err!(SauronResponse::UpstreamLlmNameExists)
        }
        Err(e) => return Err(e.into()),
    };
    route_cache::invalidate_llm_names(&global.memorydb, std::slice::from_ref(&upstream.name))
        .await?;
    info!(
        id = %upstream.id,
        name = %upstream.name,
        provider = ?upstream.provider,
        "Create upstream LLM"
    );
    let location = format!("/api/upstream-llms/{}", upstream.id);
    finish_created!(location, UpstreamLlmRespData::from(upstream));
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
            Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
            Err(e) => return Err(e.into()),
        }
    } else {
        None
    };
    let upstream = match service.update(*path, data).await {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(UpstreamLlmServiceError::NameExists) => {
            finish_err!(SauronResponse::UpstreamLlmNameExists)
        }
        Err(e) => return Err(e.into()),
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
        "Update upstream LLM"
    );
    finish_data!(UpstreamLlmRespData::from(upstream));
}

pub async fn test_upstream_llm(
    path: Path<HyUuid>,
    data: Json<UpstreamLlmTestReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn)
        .test(*path, data.into_inner().model)
        .await
    {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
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
        last_error = ?upstream.last_error,
        "Test upstream LLM"
    );
    match upstream.last_error {
        Some(last_error) => {
            finish!(JsonResponse::new(SauronResponse::UpstreamLlmTestFailed).json(last_error))
        }
        None => finish_ok!(),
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
    info!(count = upstreams.len(), "Batch delete upstream LLMs");
    finish!(JsonResponse::no_content())
}

pub async fn delete_upstream_llm(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).delete(*path).await {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
    route_cache::invalidate_llms(
        &global.memorydb,
        &[upstream.id],
        std::slice::from_ref(&upstream.name),
    )
    .await?;
    info!(id = %upstream.id, name = %upstream.name, "Delete upstream LLM");
    finish!(JsonResponse::no_content())
}
