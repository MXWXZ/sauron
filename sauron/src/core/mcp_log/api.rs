use actix_cloud::{
    actix_web::web::{Data, Path},
    response::{JsonResponse, RspResult},
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam},
};
use actix_web_validator::{QsQuery, Query};

use crate::{
    api::Sauron,
    core::mcp_log::{
        McpLogListQuery, McpLogListRespData,
        service::{McpLogService, McpLogServiceError},
    },
    finish_data,
};

/// Map an MCP log service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: McpLogServiceError) -> RspResult<JsonResponse> {
    match err {
        McpLogServiceError::NotFound => Ok(JsonResponse::not_found()),
        McpLogServiceError::Other(err) => Err(err.into()),
    }
}

pub async fn get_mcp_logs(
    pagination: Query<PaginationParam>,
    filter: QsQuery<McpLogListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = McpLogService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    let items: Vec<_> = data.into_iter().map(McpLogListRespData::from).collect();
    finish_data!(PageData::new((items, total)));
}

pub async fn get_mcp_log(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let log = match McpLogService::new(&sauron.db.conn).get(*path).await {
        Ok(log) => log,
        Err(e) => return error_response(e),
    };
    finish_data!(log);
}
