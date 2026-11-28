//! `GET /metrics` handler.

use actix_cloud::{
    actix_web::{HttpResponse, web::Data},
    response::RspResult,
    state::GlobalState,
};
use prometheus::TEXT_FORMAT;

use crate::{api::Sauron, core::metrics::service};

/// Render the Prometheus text exposition of the current runtime state.
pub async fn get_metrics(
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<HttpResponse> {
    let body = service::render(&sauron, &global).await?;
    Ok(HttpResponse::Ok().content_type(TEXT_FORMAT).body(body))
}
