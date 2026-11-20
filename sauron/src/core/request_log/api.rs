use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
    state::GlobalState,
};
use actix_cloud_extra::api::{PageData, PaginationParam};
use actix_web_validator::Query;

use crate::{api::Sauron, core::request_log::service::RequestLogService, finish_data};

pub async fn get_request_logs(
    pagination: Query<PaginationParam>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (data, total) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .list(pagination.into_inner())
        .await?;
    finish_data!(PageData::new((data, total)));
}
