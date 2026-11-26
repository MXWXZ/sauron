use actix_cloud::{
    actix_web::web::Data,
    chrono::Utc,
    response::{JsonResponse, RspResult},
};
use actix_cloud_extra::api::PaginationParam;
use actix_web_validator::Query;
use serde::Serialize;

use crate::{
    SauronResponse,
    api::Sauron,
    core::statistics::{
        StatisticsGroupQuery, StatisticsQuery, StatisticsSeriesQuery,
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
        StatisticsServiceError::TooManyPoints => {
            Ok(JsonResponse::new(SauronResponse::StatisticsTooManyPoints))
        }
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
            .summary(query.into_inner(), Utc::now())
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
            .upstreams(query.into_inner(), pagination.into_inner(), Utc::now())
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
            .virtual_keys(query.into_inner(), pagination.into_inner(), Utc::now())
            .await,
    )
}

pub async fn get_series(
    query: Query<StatisticsSeriesQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    respond(
        StatisticsService::new(&sauron.db.conn)
            .series(query.into_inner(), Utc::now())
            .await,
    )
}
