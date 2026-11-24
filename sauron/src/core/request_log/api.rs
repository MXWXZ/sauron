use actix_cloud::{
    actix_web::web::{Data, Path},
    response::{JsonResponse, RspResult},
    state::GlobalState,
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam},
};
use actix_web_validator::{QsQuery, Query};

use crate::{
    api::Sauron,
    core::request_log::{RequestLogListQuery, service::RequestLogService},
    finish, finish_data,
};

pub async fn get_request_logs(
    pagination: Query<PaginationParam>,
    filter: QsQuery<RequestLogListQuery>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (data, total) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .list(pagination.into_inner(), filter.into_inner())
        .await?;
    finish_data!(PageData::new((data, total)));
}

pub async fn get_request_log(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    match RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .detail(*path)
        .await?
    {
        Some(detail) => finish_data!(detail),
        None => finish!(JsonResponse::not_found()),
    }
}
