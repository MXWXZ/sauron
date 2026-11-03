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
const MAX_CEL_ITEMS_KEY: &str = "cache.max_cel_items";
/// Default maximum number of cached CEL programs.
const MAX_CEL_ITEMS_DEFAULT: u64 = 1024;
const LOG_DATA_KEY: &str = "request.log_data";
/// Default raw body capture switch.
const LOG_DATA_DEFAULT: bool = false;
/// Memory db key caching the raw body capture switch.
pub(crate) const LOG_DATA_CACHE_KEY: &str = "setting:request.log_data";
const SESSION_TTL_KEY: &str = "request.session_ttl";
/// Default gateway session route TTL in seconds (7 days).
pub(crate) const SESSION_TTL_DEFAULT: u64 = 3600 * 24 * 7;
/// Memory db key caching the gateway session route TTL.
pub(crate) const SESSION_TTL_CACHE_KEY: &str = "setting:request.session_ttl";

/// Settings returned to the frontend.
#[derive(Debug, Serialize)]
pub struct SettingsRespData {
    /// Login token TTL, in seconds.
    pub token_ttl: u64,
    /// Maximum number of cached CEL programs.
    pub max_cel_items: u64,
    /// Whether raw request/response bodies are captured in `request_logs`.
    pub log_data: bool,
    /// Gateway session route cache TTL, in seconds.
    pub session_ttl: u64,
}

/// Settings accepted by `PUT /settings`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Validate, Deserialize)]
pub struct SettingsReqData {
    /// Login token TTL, in seconds.
    #[validate(range(min = 60))]
    pub token_ttl: Option<u64>,
    /// Maximum number of cached CEL programs.
    #[validate(range(min = 1))]
    pub max_cel_items: Option<u64>,
    /// Whether raw request/response bodies are captured in `request_logs`.
    pub log_data: Option<bool>,
    /// Gateway session route cache TTL, in seconds.
    #[validate(range(min = 60))]
    pub session_ttl: Option<u64>,
    /// Invalidate every service cache after applying the update.
    pub flush_cache: Option<bool>,
}
