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
        upstream_mcp::{
            UpstreamMcpBatchDeleteReqData, UpstreamMcpCreateReqData, UpstreamMcpListQuery,
            UpstreamMcpListRespData, UpstreamMcpRespData, UpstreamMcpSchemaReqData,
            UpstreamMcpSchemaRespData, UpstreamMcpUpdateReqData,
            schema::fetch_tools,
            service::{UpstreamMcpService, UpstreamMcpServiceError},
        },
    },
    finish, finish_created, finish_data,
};

/// Map an upstream MCP service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: UpstreamMcpServiceError) -> RspResult<JsonResponse> {
    match err {
        UpstreamMcpServiceError::NotFound => Ok(JsonResponse::not_found()),
        UpstreamMcpServiceError::NameExists => {
            Ok(JsonResponse::new(SauronResponse::UpstreamMcpNameExists))
        }
        UpstreamMcpServiceError::InvalidUrl(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamMcpInvalidUrl).json(reason))
        }
        UpstreamMcpServiceError::InvalidHeaders(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamMcpInvalidHeaders).json(reason))
        }
        UpstreamMcpServiceError::InvalidTools(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamMcpInvalidTools).json(reason))
        }
        UpstreamMcpServiceError::SchemaFailed(reason) => {
            Ok(JsonResponse::new(SauronResponse::UpstreamMcpSchemaFailed).json(reason))
        }
        UpstreamMcpServiceError::Other(err) => Err(err.into()),
    }
}

pub async fn get_upstream_mcps(
    pagination: Query<PaginationParam>,
    filter: QsQuery<UpstreamMcpListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = UpstreamMcpService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    let items: Vec<_> = data
        .into_iter()
        .map(UpstreamMcpListRespData::from)
        .collect();
    finish_data!(PageData::new((items, total)));
}

pub async fn get_upstream_mcp(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let mcp = match UpstreamMcpService::new(&sauron.db.conn).get(*path).await {
        Ok(mcp) => mcp,
        Err(e) => return error_response(e),
    };
    finish_data!(UpstreamMcpRespData::from(mcp));
}

pub async fn create_upstream_mcp(
    data: Json<UpstreamMcpCreateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let mcp = match UpstreamMcpService::new(&sauron.db.conn).create(data).await {
        Ok(mcp) => mcp,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_mcp_names(&global.memorydb, std::slice::from_ref(&mcp.name)).await?;
    info!(
        id = %mcp.id,
        name = %mcp.name,
        "create upstream MCP"
    );
    let location = format!("/api/upstream-mcps/{}", mcp.id);
    finish_created!(location, UpstreamMcpRespData::from(mcp));
}

pub async fn update_upstream_mcp(
    path: Path<HyUuid>,
    data: Json<UpstreamMcpUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let noop = data.is_noop();
    let name_changed = data.name.is_some();
    let tools_changed = data.tools.is_some();
    let service = UpstreamMcpService::new(&sauron.db.conn);
    let old_name = if name_changed {
        match service.get(*path).await {
            Ok(old) => Some(old.name),
            Err(e) => return error_response(e),
        }
    } else {
        None
    };
    let mcp = match service.update(*path, data).await {
        Ok(mcp) => mcp,
        Err(e) => return error_response(e),
    };
    if !noop {
        let mut names = vec![mcp.name.clone()];
        if let Some(old) = old_name.filter(|old| old != &mcp.name) {
            names.push(old);
        }
        route_cache::invalidate_mcp_names(&global.memorydb, &names).await?;
        if tools_changed {
            route_cache::invalidate_mcp_tools(&global.memorydb).await?;
        }
    }
    info!(
        id = %mcp.id,
        name = %mcp.name,
        enable = mcp.enable,
        "update upstream MCP"
    );
    finish_data!(UpstreamMcpRespData::from(mcp));
}

pub async fn delete_upstream_mcp(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let mcp = match UpstreamMcpService::new(&sauron.db.conn).delete(*path).await {
        Ok(mcp) => mcp,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_mcp_names(&global.memorydb, std::slice::from_ref(&mcp.name)).await?;
    info!(id = %mcp.id, name = %mcp.name, "delete upstream MCP");
    finish!(JsonResponse::no_content())
}

pub async fn batch_delete_upstream_mcps(
    data: Json<UpstreamMcpBatchDeleteReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let service = UpstreamMcpService::new(&sauron.db.conn);
    let names: Vec<String> = service
        .find_names(&data.ids)
        .await?
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    let count = service.delete_many(&data.ids).await?;
    route_cache::invalidate_mcp_names(&global.memorydb, &names).await?;
    info!(count = count, "batch delete upstream MCPs");
    finish!(JsonResponse::no_content())
}

pub async fn get_upstream_mcp_schema(
    data: Json<UpstreamMcpSchemaReqData>,
) -> RspResult<JsonResponse> {
    let tools = match fetch_tools(data.into_inner()).await {
        Ok(tools) => tools,
        Err(e) => return error_response(e),
    };
    info!(count = tools.0.len(), "fetch upstream MCP schema");
    finish_data!(UpstreamMcpSchemaRespData { tools });
}

pub async fn test_upstream_mcp(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (mcp, result) = match UpstreamMcpService::new(&sauron.db.conn).test(*path).await {
        Ok(outcome) => outcome,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_mcp_names(&global.memorydb, std::slice::from_ref(&mcp.name)).await?;
    info!(
        id = %mcp.id,
        name = %mcp.name,
        error = ?result.error,
        "test upstream MCP"
    );
    if result.error.is_some() {
        finish!(JsonResponse::new(SauronResponse::UpstreamMcpTestFailed).json(result))
    } else {
        finish_data!(result)
    }
}
