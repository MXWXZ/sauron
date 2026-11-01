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
        router_policy::{RouterPolicyListQuery, RouterPolicyListRespData},
        virtual_key::{
            VirtualKeyBatchDeleteReqData, VirtualKeyCreateReqData, VirtualKeyListQuery,
            VirtualKeyRespData, VirtualKeyRouterPolicyIdsReqData, VirtualKeyUpdateReqData,
            invalidate_caches,
            service::{VirtualKeyService, VirtualKeyServiceError},
        },
    },
    finish, finish_created, finish_data,
};

/// Map a virtual key service error to its response. Unexpected errors are
/// propagated as-is.
fn error_response(err: VirtualKeyServiceError) -> RspResult<JsonResponse> {
    match err {
        VirtualKeyServiceError::NotFound
        | VirtualKeyServiceError::RouterPolicyNotFound
        | VirtualKeyServiceError::AuthorizationNotFound => Ok(JsonResponse::not_found()),
        VirtualKeyServiceError::NameExists => {
            Ok(JsonResponse::new(SauronResponse::VirtualKeyNameExists))
        }
        VirtualKeyServiceError::KeyExists => {
            Ok(JsonResponse::new(SauronResponse::VirtualKeyKeyExists))
        }
        VirtualKeyServiceError::Other(err) => Err(err.into()),
    }
}

pub async fn get_virtual_keys(
    pagination: Query<PaginationParam>,
    filter: QsQuery<VirtualKeyListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = VirtualKeyService::new(&sauron.db.conn)
        .list(filter.into_inner(), pagination.into_inner())
        .await?;
    finish_data!(PageData::new((
        data.into_iter()
            .map(VirtualKeyRespData::from)
            .collect::<Vec<_>>(),
        total
    )));
}

pub async fn get_virtual_key(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let vkey = match VirtualKeyService::new(&sauron.db.conn).get(*path).await {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    finish_data!(VirtualKeyRespData::from(vkey));
}

pub async fn create_virtual_key(
    data: Json<VirtualKeyCreateReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let vkey = match VirtualKeyService::new(&sauron.db.conn)
        .create(&data.name, data.priority, data.key.as_deref())
        .await
    {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    info!(
        id = %vkey.id,
        name = %vkey.name,
        priority = vkey.priority,
        generated = data.key.is_none(),
        "Create virtual key"
    );
    let location = format!("/api/virtual-keys/{}", vkey.id);
    finish_created!(location, VirtualKeyRespData::from(vkey));
}

pub async fn update_virtual_key(
    path: Path<HyUuid>,
    data: Json<VirtualKeyUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let vkey = match VirtualKeyService::new(&sauron.db.conn)
        .update(*path, data)
        .await
    {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    // Drop the cached token so a disabled key stops authenticating
    // immediately, together with its routing data.
    invalidate_caches(&global.memorydb, &vkey).await?;
    info!(
        id = %vkey.id,
        name = %vkey.name,
        priority = vkey.priority,
        enable = vkey.enable,
        "Update virtual key"
    );
    finish_data!(VirtualKeyRespData::from(vkey));
}

pub async fn batch_delete_virtual_keys(
    data: Json<VirtualKeyBatchDeleteReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let vkeys = VirtualKeyService::new(&sauron.db.conn)
        .delete_many(&data.ids)
        .await?;
    for vkey in &vkeys {
        invalidate_caches(&global.memorydb, vkey).await?;
    }
    info!(count = vkeys.len(), "Batch delete virtual keys");
    finish!(JsonResponse::no_content())
}

pub async fn delete_virtual_key(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let vkey = match VirtualKeyService::new(&sauron.db.conn).delete(*path).await {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    invalidate_caches(&global.memorydb, &vkey).await?;
    info!(id = %vkey.id, name = %vkey.name, "Delete virtual key");
    finish!(JsonResponse::no_content())
}

pub async fn get_virtual_key_router_policies(
    path: Path<HyUuid>,
    pagination: Query<PaginationParam>,
    filter: QsQuery<RouterPolicyListQuery>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let (data, total) = match VirtualKeyService::new(&sauron.db.conn)
        .list_router_policies(*path, filter.into_inner(), pagination.into_inner())
        .await
    {
        Ok(data) => data,
        Err(e) => return error_response(e),
    };
    finish_data!(PageData::new((
        RouterPolicyListRespData::from_models(data),
        total
    )));
}

pub async fn add_virtual_key_router_policies(
    path: Path<HyUuid>,
    data: Json<VirtualKeyRouterPolicyIdsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let id = *path;
    let policies = match VirtualKeyService::new(&sauron.db.conn)
        .authorize_router_policies(id, data.into_inner().ids)
        .await
    {
        Ok(policies) => policies,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_vk(&global.memorydb, id).await?;
    info!(
        vkid = %id,
        count = policies.len(),
        "Authorize virtual key router policies"
    );
    let location = format!("/api/virtual-keys/{id}/router-policies");
    finish_created!(location, RouterPolicyListRespData::from_models(policies));
}

pub async fn batch_delete_virtual_key_router_policies(
    path: Path<HyUuid>,
    data: Json<VirtualKeyRouterPolicyIdsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let id = *path;
    let count = match VirtualKeyService::new(&sauron.db.conn)
        .delete_router_policies(id, &data.into_inner().ids)
        .await
    {
        Ok(count) => count,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_vk(&global.memorydb, id).await?;
    info!(
        vkid = %id,
        count,
        "Batch delete virtual key router policies"
    );
    finish!(JsonResponse::no_content())
}

pub async fn delete_virtual_key_router_policy(
    path: Path<(HyUuid, HyUuid)>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let (id, policy_id) = *path;
    match VirtualKeyService::new(&sauron.db.conn)
        .delete_router_policy(id, policy_id)
        .await
    {
        Ok(()) => {}
        Err(e) => return error_response(e),
    }
    route_cache::invalidate_vk(&global.memorydb, id).await?;
    info!(
        vkid = %id,
        rpid = %policy_id,
        "Delete virtual key router policy"
    );
    finish!(JsonResponse::no_content())
}
