use actix_cloud::{
    actix_web::web::{Data, Path},
    response::{JsonResponse, RspResult},
    tracing::info,
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam, TimeParam},
};
use actix_web_validator::{QsQuery, Query};

use crate::{
    api::Sauron,
    core::request_log::{
        RequestLogDeleteQuery, RequestLogDetailRespData, RequestLogListChain, RequestLogListQuery,
        RequestLogListRespData,
        service::{RequestLogService, RequestLogServiceError},
    },
    finish, finish_data,
};

/// Map a request log service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: RequestLogServiceError) -> RspResult<JsonResponse> {
    match err {
        RequestLogServiceError::NotFound => Ok(JsonResponse::not_found()),
        RequestLogServiceError::Other(err) => Err(err.into()),
    }
}

pub async fn get_request_logs(
    pagination: Query<PaginationParam>,
    filter: QsQuery<RequestLogListQuery>,
    time: QsQuery<TimeParam>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = RequestLogService::new(&sauron.db.conn)
        .list(
            filter.into_inner(),
            time.into_inner(),
            pagination.into_inner(),
        )
        .await?;
    finish_data!(PageData::new((
        data.into_iter()
            .map(|item| RequestLogListChain {
                log: RequestLogListRespData::from(item.root),
                chain: item
                    .chain
                    .into_iter()
                    .map(RequestLogListRespData::from)
                    .collect(),
            })
            .collect::<Vec<_>>(),
        total
    )));
}

pub async fn get_request_log(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let service = RequestLogService::new(&sauron.db.conn);
    let log = match service.get(*path).await {
        Ok(log) => log,
        Err(e) => return error_response(e),
    };
    let bodies = service.find_bodies(*path).await?;
    let (request_body, response_body) = match bodies {
        Some(body) => (body.request_body, body.response_body),
        None => (None, None),
    };
    finish_data!(RequestLogDetailRespData {
        log,
        request_body,
        response_body,
    })
}

pub async fn delete_request_logs(
    query: QsQuery<RequestLogDeleteQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let before = query.into_inner().before;
    let count = RequestLogService::new(&sauron.db.conn)
        .delete_all(before)
        .await?;
    info!(count, before = ?before, "Delete request logs");
    finish!(JsonResponse::no_content())
}
