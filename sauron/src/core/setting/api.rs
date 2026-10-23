use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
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
    let ttl = SettingService::new(&sauron.db.conn).get_token_ttl().await?;
    finish_data!(SettingsRespData {
        token_ttl: ttl.as_secs(),
    });
}

pub async fn update_settings(
    data: Json<SettingsReqData>,
    sauron: Data<Sauron>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let tx = sauron.db.conn.begin().await?;
    let service = SettingService::new(&tx);
    let ttl = match data.token_ttl {
        Some(token_ttl) => service.set_token_ttl(token_ttl).await?,
        None => service.get_token_ttl().await?,
    };
    tx.commit().await?;
    info!(token_ttl = ?data.token_ttl, "Update settings");
    finish_data!(SettingsRespData {
        token_ttl: ttl.as_secs(),
    });
}
