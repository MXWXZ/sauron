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
        router_policy::{
            RouterPolicyBatchDeleteReqData, RouterPolicyCheckCelReqData, RouterPolicyCreateReqData,
            RouterPolicyListQuery, RouterPolicyListRespData, RouterPolicyRespData,
            RouterPolicyUpdateReqData,
            service::{RouterPolicyService, RouterPolicyServiceError, check_cel},
        },
    },
    finish, finish_created, finish_data, finish_ok,
};

/// Map a router policy service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: RouterPolicyServiceError) -> RspResult<JsonResponse> {
    match err {
        RouterPolicyServiceError::NotFound => Ok(JsonResponse::not_found()),
        RouterPolicyServiceError::NameExists => {
            Ok(JsonResponse::new(SauronResponse::RouterPolicyNameExists))
        }
        RouterPolicyServiceError::PriorityExists => Ok(JsonResponse::new(
            SauronResponse::RouterPolicyPriorityExists,
        )),
        RouterPolicyServiceError::InvalidCel(detail) => {
            Ok(JsonResponse::new(SauronResponse::RouterPolicyInvalidCel).json(detail))
        }
        RouterPolicyServiceError::Other(err) => Err(err.into()),
    }
}

pub async fn get_router_policies(
    pagination: Query<PaginationParam>,
    filter: QsQuery<RouterPolicyListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = RouterPolicyService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    finish_data!(PageData::new((
        RouterPolicyListRespData::from_models(data),
        total
    )));
}

pub async fn get_router_policy(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let policy = match RouterPolicyService::new(&sauron.db.conn).get(*path).await {
        Ok(policy) => policy,
        Err(e) => return error_response(e),
    };
    finish_data!(RouterPolicyRespData::from(policy));
}

pub async fn create_router_policy(
    data: Json<RouterPolicyCreateReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let policy = match RouterPolicyService::new(&sauron.db.conn)
        .create(data.into_inner(), &sauron.cel)
        .await
    {
        Ok(policy) => policy,
        Err(e) => return error_response(e),
    };
    info!(
        id = %policy.id,
        name = %policy.name,
        priority = policy.priority,
        "Create router policy"
    );
    let location = format!("/api/router-policies/{}", policy.id);
    finish_created!(location, RouterPolicyRespData::from(policy));
}

pub async fn update_router_policy(
    path: Path<HyUuid>,
    data: Json<RouterPolicyUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let policy = match RouterPolicyService::new(&sauron.db.conn)
        .update(*path, data.into_inner(), &sauron.cel)
        .await
    {
        Ok(policy) => policy,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_policies(&global.memorydb, &[policy.id]).await?;
    info!(
        id = %policy.id,
        name = %policy.name,
        enable = policy.enable,
        "Update router policy"
    );
    finish_data!(RouterPolicyRespData::from(policy));
}

pub async fn check_router_policy_cel(
    data: Json<RouterPolicyCheckCelReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    match check_cel(&sauron.cel, &data.expr) {
        Ok(()) => finish_ok!(),
        Err(e) => error_response(e),
    }
}

pub async fn batch_delete_router_policies(
    data: Json<RouterPolicyBatchDeleteReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let count = RouterPolicyService::new(&sauron.db.conn)
        .delete_many(&data.ids)
        .await?;
    route_cache::invalidate_policies(&global.memorydb, &data.ids).await?;
    info!(count, "Batch delete router policies");
    finish!(JsonResponse::no_content())
}

pub async fn delete_router_policy(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let policy = match RouterPolicyService::new(&sauron.db.conn)
        .delete(*path)
        .await
    {
        Ok(policy) => policy,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_policies(&global.memorydb, &[policy.id]).await?;
    info!(id = %policy.id, name = %policy.name, "Delete router policy");
    finish!(JsonResponse::no_content())
}
