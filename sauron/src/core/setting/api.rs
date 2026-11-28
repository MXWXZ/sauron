use std::time::Duration;

use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::info,
};
use actix_web_validator::Json;
use sea_orm::TransactionTrait;

use crate::{
    SauronResponse,
    api::Sauron,
    core::setting::{
        AUTH_TOKEN_TTL, BILLING_CURRENCY, CACHE_MAX_CEL_ITEMS, CACHE_MAX_REQUEST_BODY_BUFFER,
        METRICS_TOKEN, REQUEST_LOG_DATA, REQUEST_SESSION_TTL, SettingsReqData,
        service::{SettingService, invalidate_cached},
    },
    finish_data, finish_err,
};

pub async fn get_settings(sauron: Data<Sauron>) -> RspResult<JsonResponse> {
    let service = SettingService::new(&sauron.db.conn);
    let values = service.get_values().await?;
    finish_data!(values);
}

pub async fn update_settings(
    data: Json<SettingsReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let data = data.into_inner();
    let flush_cache = data.flush_cache;
    let token_ttl = data.auth.token_ttl;
    let max_cel_items = data.cache.max_cel_items;
    let max_request_body_buffer = data.cache.max_request_body_buffer;
    let log_data = data.request.log_data;
    let session_ttl = data.request.session_ttl;
    let currency = data.billing.currency;
    let metrics_token = data.metrics.token;

    if let Some(value) = max_request_body_buffer
        && value >= sauron.config.cache.max_size
    {
        finish_err!(SauronResponse::SettingMaxRequestBodyBufferTooLarge);
    }

    let tx = sauron.db.conn.begin().await?;
    let service = SettingService::new(&tx);
    let mut values = service.get_values().await?;
    if let Some(ttl) = token_ttl {
        values.auth.token_ttl = service
            .set(&AUTH_TOKEN_TTL, Duration::from_secs(ttl))
            .await?
            .as_secs();
    }
    if let Some(max_cel_items) = max_cel_items {
        values.cache.max_cel_items = service.set(&CACHE_MAX_CEL_ITEMS, max_cel_items).await?;
    }
    if let Some(max_request_body_buffer) = max_request_body_buffer {
        values.cache.max_request_body_buffer = service
            .set(&CACHE_MAX_REQUEST_BODY_BUFFER, max_request_body_buffer)
            .await?;
    }
    if let Some(enable) = log_data {
        values.request.log_data = service.set(&REQUEST_LOG_DATA, enable).await?;
    }
    if let Some(ttl) = session_ttl {
        values.request.session_ttl = service
            .set(&REQUEST_SESSION_TTL, Duration::from_secs(ttl))
            .await?
            .as_secs();
    }
    if let Some(currency) = &currency {
        values.billing.currency = service.set(&BILLING_CURRENCY, currency.clone()).await?;
    }
    if let Some(token) = &metrics_token {
        values.metrics.token = service.set(&METRICS_TOKEN, token.clone()).await?;
    }
    tx.commit().await?;
    sauron.cel.set_max(values.cache.max_cel_items);
    if log_data.is_some() {
        invalidate_cached(&global.memorydb, &REQUEST_LOG_DATA).await?;
    }
    if max_request_body_buffer.is_some() {
        invalidate_cached(&global.memorydb, &CACHE_MAX_REQUEST_BODY_BUFFER).await?;
    }
    if session_ttl.is_some() {
        invalidate_cached(&global.memorydb, &REQUEST_SESSION_TTL).await?;
    }
    if metrics_token.is_some() {
        invalidate_cached(&global.memorydb, &METRICS_TOKEN).await?;
    }
    if flush_cache == Some(true) {
        global.memorydb.flush().await?;
        sauron.cel.clear();
    }
    info!(
        token_ttl = ?token_ttl,
        max_cel_items = ?max_cel_items,
        max_request_body_buffer = ?max_request_body_buffer,
        log_data = ?log_data,
        session_ttl = ?session_ttl,
        currency = ?currency,
        metrics_token_updated = metrics_token.is_some(),
        flush_cache = ?flush_cache,
        "update settings"
    );
    finish_data!(values);
}
