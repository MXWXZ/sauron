use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::info,
};
use actix_web_validator::Json;
use sea_orm::TransactionTrait;

use crate::{
    api::Sauron,
    core::setting::{SettingsReqData, SettingsRespData, service::SettingService},
    finish_data,
};

pub async fn get_settings(sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let service = SettingService::new(&sauron.db.conn);
    let token_ttl = service.get_token_ttl().await?;
    let max_cel_items = service.get_max_cel_items().await?;
    finish_data!(SettingsRespData {
        token_ttl: token_ttl.as_secs(),
        max_cel_items,
    });
}

pub async fn update_settings(
    data: Json<SettingsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let tx = sauron.db.conn.begin().await?;
    let service = SettingService::new(&tx);
    let token_ttl = match data.token_ttl {
        Some(token_ttl) => service.set_token_ttl(token_ttl).await?,
        None => service.get_token_ttl().await?,
    };
    let max_cel_items = match data.max_cel_items {
        Some(max_cel_items) => service.set_max_cel_items(max_cel_items).await?,
        None => service.get_max_cel_items().await?,
    };
    tx.commit().await?;
    sauron.cel.set_max(max_cel_items);
    if data.flush_cache == Some(true) {
        global.memorydb.flush().await?;
        sauron.cel.clear();
    }
    info!(
        token_ttl = ?data.token_ttl,
        max_cel_items = ?data.max_cel_items,
        flush_cache = ?data.flush_cache,
        "Update settings"
    );
    finish_data!(SettingsRespData {
        token_ttl: token_ttl.as_secs(),
        max_cel_items,
    });
}
