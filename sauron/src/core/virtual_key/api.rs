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
        auth,
        virtual_key::{
            VirtualKeyBatchDeleteReqData, VirtualKeyCreateReqData, VirtualKeyListQuery,
            VirtualKeyRespData, VirtualKeyUpdateReqData,
            service::{VirtualKeyService, VirtualKeyServiceError},
        },
    },
    finish, finish_created, finish_data, finish_err,
};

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
        Err(VirtualKeyServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
    finish_data!(VirtualKeyRespData::from(vkey));
}

pub async fn create_virtual_key(
    data: Json<VirtualKeyCreateReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let vkey = match VirtualKeyService::new(&sauron.db.conn)
        .create(&data.name, data.key.as_deref())
        .await
    {
        Ok(vkey) => vkey,
        Err(VirtualKeyServiceError::NameExists) => {
            finish_err!(SauronResponse::VirtualKeyNameExists)
        }
        Err(VirtualKeyServiceError::KeyExists) => finish_err!(SauronResponse::VirtualKeyKeyExists),
        Err(e) => return Err(e.into()),
    };
    info!(
        id = %vkey.id,
        name = %vkey.name,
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
        Err(VirtualKeyServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(VirtualKeyServiceError::NameExists) => {
            finish_err!(SauronResponse::VirtualKeyNameExists)
        }
        Err(e) => return Err(e.into()),
    };
    // Drop the cached token so a disabled key stops authenticating
    // immediately; deleting an absent cache entry is a no-op.
    auth::invalidate_vkey(&global.memorydb, &vkey.key).await?;
    info!(
        id = %vkey.id,
        name = %vkey.name,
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
    // Drop the cached tokens so deleted keys stop authenticating immediately;
    // deleting an absent cache entry is a no-op.
    for vkey in &vkeys {
        auth::invalidate_vkey(&global.memorydb, &vkey.key).await?;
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
        Err(VirtualKeyServiceError::NotFound) => finish!(JsonResponse::not_found()),
        Err(e) => return Err(e.into()),
    };
    // Drop the cached token so the deleted key stops authenticating
    // immediately; deleting an absent cache entry is a no-op.
    auth::invalidate_vkey(&global.memorydb, &vkey.key).await?;
    info!(id = %vkey.id, name = %vkey.name, "Delete virtual key");
    finish!(JsonResponse::no_content())
}
