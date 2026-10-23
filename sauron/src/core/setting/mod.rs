use serde::{Deserialize, Serialize};
use validator::Validate;

pub mod api;
mod repo;
pub mod service;

const ADMIN_USERNAME_KEY: &str = "admin.username";
/// Maximum admin username length, in characters.
pub const ADMIN_USERNAME_MAX_LEN: u64 = 32;
const ADMIN_PASSWORD_KEY: &str = "admin.password";
const TOKEN_TTL_KEY: &str = "auth.token_ttl";
/// Default login token TTL in seconds (7 days).
const TOKEN_TTL_DEFAULT: u64 = 3600 * 24 * 7;

/// Settings returned to the frontend.
#[derive(Debug, Serialize)]
pub struct SettingsRespData {
    /// Login token TTL, in seconds.
    pub token_ttl: u64,
}

/// Settings accepted by `PUT /settings`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Validate, Deserialize)]
pub struct SettingsReqData {
    /// Login token TTL, in seconds.
    #[validate(range(min = 60))]
    pub token_ttl: Option<u64>,
}
