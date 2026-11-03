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
    core::setting::{
        SettingsReqData, SettingsRespData,
        service::{SettingService, invalidate_log_data_cache, invalidate_session_ttl_cache},
    },
    finish_data,
};

pub async fn get_settings(sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let service = SettingService::new(&sauron.db.conn);
    let values = service.get_values().await?;
    finish_data!(SettingsRespData {
        token_ttl: values.token_ttl.as_secs(),
        max_cel_items: values.max_cel_items,
        log_data: values.log_data,
        session_ttl: values.session_ttl.as_secs(),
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
    let values = service.get_values().await?;
    let token_ttl = match data.token_ttl {
        Some(token_ttl) => service.set_token_ttl(token_ttl).await?,
        None => values.token_ttl,
    };
    let max_cel_items = match data.max_cel_items {
        Some(max_cel_items) => service.set_max_cel_items(max_cel_items).await?,
        None => values.max_cel_items,
    };
    let (log_data, log_changed) = match data.log_data {
        Some(enable) => (service.set_request_log_data(enable).await?, true),
        None => (values.log_data, false),
    };
    let (session_ttl, session_ttl_changed) = match data.session_ttl {
        Some(ttl) => (service.set_session_ttl(ttl).await?, true),
        None => (values.session_ttl, false),
    };
    tx.commit().await?;
    sauron.cel.set_max(max_cel_items);
    if log_changed {
        invalidate_log_data_cache(&global.memorydb).await?;
    }
    if session_ttl_changed {
        invalidate_session_ttl_cache(&global.memorydb).await?;
    }
    if data.flush_cache == Some(true) {
        global.memorydb.flush().await?;
        sauron.cel.clear();
    }
    info!(
        token_ttl = ?data.token_ttl,
        max_cel_items = ?data.max_cel_items,
        log_data = ?data.log_data,
        session_ttl = ?data.session_ttl,
        flush_cache = ?data.flush_cache,
        "Update settings"
    );
    finish_data!(SettingsRespData {
        token_ttl: token_ttl.as_secs(),
        max_cel_items,
        log_data,
        session_ttl: session_ttl.as_secs(),
    });
}
