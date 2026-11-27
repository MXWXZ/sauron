use actix_cloud::{
    actix_web::web::{Data, Path},
    chrono::Utc,
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::{info, warn},
};
use actix_cloud_extra::{
    HyUuid,
    api::{PageData, PaginationParam},
};
use actix_web_validator::{Json, QsQuery, Query};
use sea_orm::TransactionTrait;

use crate::{
    SauronResponse,
    api::Sauron,
    core::{
        billing, route_cache,
        router_policy::{RouterPolicyListQuery, RouterPolicyListRespData},
        virtual_key::{
            VirtualKeyBatchDeleteReqData, VirtualKeyCreateReqData, VirtualKeyListQuery,
            VirtualKeyMcpToolGrantsReqData, VirtualKeyRespData, VirtualKeyRouterPolicyIdsReqData,
            VirtualKeyUpdateReqData, invalidate_caches,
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
        | VirtualKeyServiceError::AuthorizationNotFound
        | VirtualKeyServiceError::UpstreamMcpNotFound => Ok(JsonResponse::not_found()),
        VirtualKeyServiceError::NameExists => {
            Ok(JsonResponse::new(SauronResponse::VirtualKeyNameExists))
        }
        VirtualKeyServiceError::KeyExists => {
            Ok(JsonResponse::new(SauronResponse::VirtualKeyKeyExists))
        }
        VirtualKeyServiceError::McpToolNotFound(tool) => {
            Ok(JsonResponse::new(SauronResponse::VirtualKeyMcpToolNotFound).json(tool))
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
    let now = Utc::now();
    let usages = billing::virtual_key_quota_usage_many(&sauron.db.conn, &data, now).await?;
    let items: Vec<_> = data
        .into_iter()
        .zip(usages)
        .map(|(vkey, usage)| VirtualKeyRespData::new(vkey, usage))
        .collect();
    finish_data!(PageData::new((items, total)));
}

pub async fn get_virtual_key(path: Path<HyUuid>, sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let vkey = match VirtualKeyService::new(&sauron.db.conn).get(*path).await {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    let usage =
        billing::virtual_key_quota_usage(&sauron.db.conn, vkey.id, &vkey.quota, Utc::now()).await?;
    finish_data!(VirtualKeyRespData::new(vkey, usage));
}

pub async fn create_virtual_key(
    data: Json<VirtualKeyCreateReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let quota = data.quota.clone().unwrap_or_default();
    let vkey = match VirtualKeyService::new(&sauron.db.conn)
        .create(&data.name, data.priority, data.key.as_deref(), quota)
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
        "create virtual key"
    );
    let usage = billing::virtual_key_empty_quota_usage(&vkey.quota, Utc::now());
    let location = format!("/api/virtual-keys/{}", vkey.id);
    finish_created!(location, VirtualKeyRespData::new(vkey, usage));
}

pub async fn update_virtual_key(
    path: Path<HyUuid>,
    data: Json<VirtualKeyUpdateReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let quota_changed = data.quota.is_some();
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
    if quota_changed
        && (vkey.quota.daily.is_some() || vkey.quota.monthly.is_some())
        && let Err(err) =
            billing::backfill_virtual_key(&sauron.db.conn, vkey.id, &vkey.quota, Utc::now()).await
    {
        warn!(
            id = %vkey.id,
            error = %err,
            "failed to backfill virtual key usage"
        );
    }
    let usage =
        billing::virtual_key_quota_usage(&sauron.db.conn, vkey.id, &vkey.quota, Utc::now()).await?;
    info!(
        id = %vkey.id,
        name = %vkey.name,
        priority = vkey.priority,
        enable = vkey.enable,
        "update virtual key"
    );
    finish_data!(VirtualKeyRespData::new(vkey, usage));
}

pub async fn reset_virtual_key_usage(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let vkey = match VirtualKeyService::new(&sauron.db.conn).get(*path).await {
        Ok(vkey) => vkey,
        Err(e) => return error_response(e),
    };
    let now = Utc::now();
    let tx = sauron.db.conn.begin().await?;
    billing::reset_virtual_key_usage(&tx, vkey.id, &vkey.quota, now).await?;
    tx.commit().await?;
    let usage =
        billing::virtual_key_quota_usage(&sauron.db.conn, vkey.id, &vkey.quota, now).await?;
    info!(
        id = %vkey.id,
        name = %vkey.name,
        "reset virtual key usage"
    );
    finish_data!(VirtualKeyRespData::new(vkey, usage));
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
    if let Err(err) = billing::delete_virtual_key_usage_many(
        &sauron.db.conn,
        &vkeys.iter().map(|vkey| vkey.id).collect::<Vec<_>>(),
    )
    .await
    {
        warn!(error = %err, "failed to delete virtual key usage");
    }
    info!(count = vkeys.len(), "batch delete virtual keys");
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
    if let Err(err) = billing::delete_virtual_key_usage(&sauron.db.conn, vkey.id).await {
        warn!(id = %vkey.id, error = %err, "failed to delete virtual key usage");
    }
    info!(id = %vkey.id, name = %vkey.name, "delete virtual key");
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
        "authorize virtual key router policies"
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
        "batch delete virtual key router policies"
    );
    finish!(JsonResponse::no_content())
}

pub async fn get_virtual_key_mcp_tools(
    path: Path<HyUuid>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let data = match VirtualKeyService::new(&sauron.db.conn)
        .list_mcp_tools(*path)
        .await
    {
        Ok(data) => data,
        Err(e) => return error_response(e),
    };
    finish_data!(data)
}

pub async fn add_virtual_key_mcp_tools(
    path: Path<HyUuid>,
    data: Json<VirtualKeyMcpToolGrantsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let id = *path;
    let data = data.into_inner();
    let upstream_ids = data.upstream_ids();
    let data = match VirtualKeyService::new(&sauron.db.conn)
        .authorize_mcp_tools(id, data)
        .await
    {
        Ok(data) => data,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_mcp_tools_for(&global.memorydb, id, &upstream_ids).await?;
    info!(
        vkid = %id,
        groups = data.items.len(),
        "authorize virtual key MCP tools"
    );
    let location = format!("/api/virtual-keys/{id}/mcp-tools");
    finish_created!(location, data);
}

pub async fn batch_delete_virtual_key_mcp_tools(
    path: Path<HyUuid>,
    data: Json<VirtualKeyMcpToolGrantsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let id = *path;
    let data = data.into_inner();
    let upstream_ids = data.upstream_ids();
    let count = match VirtualKeyService::new(&sauron.db.conn)
        .delete_mcp_tools(id, data)
        .await
    {
        Ok(count) => count,
        Err(e) => return error_response(e),
    };
    route_cache::invalidate_mcp_tools_for(&global.memorydb, id, &upstream_ids).await?;
    info!(vkid = %id, count, "revoke virtual key MCP tools");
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
        "delete virtual key router policy"
    );
    finish!(JsonResponse::no_content())
}
