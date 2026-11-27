use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
};
use actix_cloud_extra::api::PaginationParam;
use actix_web_validator::Query;
use serde::Serialize;

use crate::{
    SauronResponse,
    api::Sauron,
    core::statistics::{
        McpStatisticsSeriesQuery, StatisticsGroupQuery, StatisticsQuery, StatisticsSeriesQuery,
        service::{StatisticsService, StatisticsServiceError},
    },
};

/// Map a statistics service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: StatisticsServiceError) -> RspResult<JsonResponse> {
    match err {
        StatisticsServiceError::InvalidRange => {
            Ok(JsonResponse::new(SauronResponse::StatisticsRangeInvalid))
        }
        StatisticsServiceError::SeriesIdRequired => Ok(JsonResponse::new(
            SauronResponse::StatisticsSeriesIdRequired,
        )),
        StatisticsServiceError::SeriesToolRequired => Ok(JsonResponse::new(
            SauronResponse::StatisticsSeriesToolRequired,
        )),
        StatisticsServiceError::Other(err) => Err(err.into()),
    }
}

fn respond<T: Serialize>(result: Result<T, StatisticsServiceError>) -> RspResult<JsonResponse> {
    match result {
        Ok(data) => Ok(JsonResponse::new(SauronResponse::Success).json(data)),
        Err(err) => error_response(err),
    }
}

pub async fn get_summary(
    query: Query<StatisticsQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .summary(query.into_inner())
            .await,
    )
}

pub async fn get_upstreams(
    pagination: Query<PaginationParam>,
    query: Query<StatisticsGroupQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .upstreams(query.into_inner(), pagination.into_inner())
            .await,
    )
}

pub async fn get_virtual_keys(
    pagination: Query<PaginationParam>,
    query: Query<StatisticsGroupQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .virtual_keys(query.into_inner(), pagination.into_inner())
            .await,
    )
}

pub async fn get_series(
    query: Query<StatisticsSeriesQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .series(query.into_inner())
            .await,
    )
}

pub async fn get_mcp_summary(
    query: Query<StatisticsQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .mcps_summary(query.into_inner())
            .await,
    )
}

pub async fn get_mcp_upstreams(
    pagination: Query<PaginationParam>,
    query: Query<StatisticsGroupQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .mcps_upstreams(query.into_inner(), pagination.into_inner())
            .await,
    )
}

pub async fn get_mcp_virtual_keys(
    pagination: Query<PaginationParam>,
    query: Query<StatisticsGroupQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .mcps_virtual_keys(query.into_inner(), pagination.into_inner())
            .await,
    )
}

pub async fn get_mcp_tools(
    pagination: Query<PaginationParam>,
    query: Query<StatisticsGroupQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .mcps_tools(query.into_inner(), pagination.into_inner())
            .await,
    )
}

pub async fn get_mcp_series(
    query: Query<McpStatisticsSeriesQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .mcps_series(query.into_inner())
            .await,
    )
}
