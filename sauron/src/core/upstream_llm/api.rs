use actix_cloud::{
    actix_web::web::{Data, Path},
    response::{JsonResponse, RspResult},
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
    core::upstream_llm::{
        UpstreamLlmBatchDeleteReqData, UpstreamLlmCreateReqData, UpstreamLlmListQuery,
        UpstreamLlmListRespData, UpstreamLlmRespData, UpstreamLlmTestReqData,
        UpstreamLlmUpdateReqData,
        service::{UpstreamLlmService, UpstreamLlmServiceError},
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
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).create(data).await {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NameExists) => {
            finish_err!(SauronResponse::UpstreamLlmNameExists)
        }
        Err(e) => return Err(e.into()),
    };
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
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn)
        .update(*path, data.into_inner())
        .await
    {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(UpstreamLlmServiceError::NameExists) => {
            finish_err!(SauronResponse::UpstreamLlmNameExists)
        }
        Err(e) => return Err(e.into()),
    };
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
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn)
        .test(*path, data.into_inner().model)
        .await
    {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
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
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let count = UpstreamLlmService::new(&sauron.db.conn)
        .delete_many(&data.ids)
        .await?;
    info!(count, "Batch delete upstream LLMs");
    finish!(JsonResponse::no_content())
}

pub async fn delete_upstream_llm(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let upstream = match UpstreamLlmService::new(&sauron.db.conn).delete(*path).await {
        Ok(upstream) => upstream,
        Err(UpstreamLlmServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
    info!(id = %upstream.id, name = %upstream.name, "Delete upstream LLM");
    finish!(JsonResponse::no_content())
}
