use std::sync::Arc;

use actix_cloud::{
    anyhow::Result,
    chrono::{DateTime, Utc},
    memorydb::MemoryDB,
};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::setting::ADMIN_USERNAME_MAX_LEN;

pub mod api;
mod repo;
pub mod service;

#[derive(Debug, Validate, Deserialize)]
pub struct SigninReqData {
    #[validate(length(min = 1, max = ADMIN_USERNAME_MAX_LEN))]
    pub username: String,
    #[validate(length(min = 1))]
    pub password: String,
}

/// Sign-in response data.
#[derive(Debug, Serialize)]
pub struct SigninRespData {
    /// Raw login token.
    pub token: String,
    /// Token expiration time, RFC3339 format.
    pub expired_at: DateTime<Utc>,
}

/// Remove the cached token data of a virtual key, so that a disabled or
/// deleted key stops authenticating immediately.
pub async fn invalidate_vkey(memorydb: &Arc<dyn MemoryDB>, vkey: &str) -> Result<()> {
    repo::AuthRepo::delete_token(memorydb, vkey).await
}
