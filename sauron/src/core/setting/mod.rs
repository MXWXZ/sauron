use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use validator::Validate;

pub mod api;
mod repo;
pub mod service;

/// Admin username setting key.
const ADMIN_USERNAME_KEY: &str = "admin.username";
/// Maximum admin username length, in characters.
pub const ADMIN_USERNAME_MAX_LEN: u64 = 32;
/// Admin password setting key.
const ADMIN_PASSWORD_KEY: &str = "admin.password";

/// A typed runtime setting: its database key, default value and optional
/// memory db cache key, with generic get/set/cache operations in
/// [`service::SettingService`].
pub struct SettingDef<T> {
    /// Database key in the `settings` table.
    pub key: &'static str,
    /// Default value written by `init_setting` when the key is missing.
    pub default: T,
    /// Memory db key caching the value, when the setting is read on hot paths.
    pub cache_key: Option<&'static str>,
}

/// Object-safe view of [`SettingDef`] for bulk initialization and cache
/// invalidation.
pub trait SettingMeta: Sync {
    /// Database key.
    fn key(&self) -> &'static str;
    /// Default value rendered in its storage representation.
    fn default_value(&self) -> String;
    /// Memory db key, if the setting is cached.
    fn cache_key(&self) -> Option<&'static str>;
}

impl<T: SettingValue> SettingMeta for SettingDef<T> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn default_value(&self) -> String {
        self.default.format()
    }

    fn cache_key(&self) -> Option<&'static str> {
        self.cache_key
    }
}

/// Value stored as a string in the `settings` table.
pub trait SettingValue: Sized + Send + Sync + 'static {
    /// Parse the stored representation.
    fn parse(value: &str) -> Result<Self>;
    /// Render the value for storage.
    fn format(&self) -> String;
}

impl SettingValue for u64 {
    fn parse(value: &str) -> Result<Self> {
        Ok(value.parse()?)
    }

    fn format(&self) -> String {
        self.to_string()
    }
}

impl SettingValue for bool {
    fn parse(value: &str) -> Result<Self> {
        Ok(value.parse()?)
    }

    fn format(&self) -> String {
        self.to_string()
    }
}

impl SettingValue for Duration {
    fn parse(value: &str) -> Result<Self> {
        Ok(Self::from_secs(value.parse()?))
    }

    fn format(&self) -> String {
        self.as_secs().to_string()
    }
}

impl SettingValue for String {
    fn parse(value: &str) -> Result<Self> {
        Ok(value.to_owned())
    }

    fn format(&self) -> String {
        self.clone()
    }
}

/// Login token TTL.
pub static AUTH_TOKEN_TTL: SettingDef<Duration> = SettingDef {
    key: "auth.token_ttl",
    default: Duration::from_secs(3600 * 24 * 7),
    cache_key: None,
};

/// Maximum number of cached CEL programs.
pub static CACHE_MAX_CEL_ITEMS: SettingDef<u64> = SettingDef {
    key: "cache.max_cel_items",
    default: 1024,
    cache_key: None,
};

/// Maximum request body buffer size, in bytes (4 MiB).
pub static CACHE_MAX_REQUEST_BODY_BUFFER: SettingDef<u64> = SettingDef {
    key: "cache.max_request_body_buffer",
    default: 4 * 1024 * 1024,
    cache_key: Some("setting:cache.max_request_body_buffer"),
};

/// Whether raw request/response bodies are captured in `request_log_bodies`.
pub static REQUEST_LOG_DATA: SettingDef<bool> = SettingDef {
    key: "request.log_data",
    default: false,
    cache_key: Some("setting:request.log_data"),
};

/// Gateway session route cache TTL.
pub static REQUEST_SESSION_TTL: SettingDef<Duration> = SettingDef {
    key: "request.session_ttl",
    default: Duration::from_secs(3600 * 24),
    cache_key: Some("setting:request.session_ttl"),
};

/// Dedicated bearer token for the `/metrics` endpoint; empty disables it.
pub static METRICS_TOKEN: SettingDef<String> = SettingDef {
    key: "metrics.token",
    default: String::new(),
    cache_key: Some("setting:metrics.token"),
};

/// Default currency label of prices and quotas.
pub const DEFAULT_BILLING_CURRENCY: &str = "CNY";

/// Currency label of prices and quotas.
pub static BILLING_CURRENCY: SettingDef<String> = SettingDef {
    key: "billing.currency",
    // The empty stored value means `DEFAULT_BILLING_CURRENCY`.
    default: String::new(),
    cache_key: None,
};

/// Every runtime setting, used to initialize missing rows.
pub static DEFAULTS: &[&dyn SettingMeta] = &[
    &AUTH_TOKEN_TTL,
    &CACHE_MAX_CEL_ITEMS,
    &CACHE_MAX_REQUEST_BODY_BUFFER,
    &REQUEST_LOG_DATA,
    &REQUEST_SESSION_TTL,
    &BILLING_CURRENCY,
    &METRICS_TOKEN,
];

/// Settings returned to the frontend.
#[derive(Debug, Serialize)]
pub struct SettingsRespData {
    /// Authentication settings.
    pub auth: AuthSettings,
    /// Cache settings.
    pub cache: CacheSettings,
    /// Request logging and gateway session settings.
    pub request: RequestSettings,
    /// Billing settings.
    pub billing: BillingSettings,
    /// Metrics endpoint settings.
    pub metrics: MetricsSettings,
}

/// Authentication settings.
#[derive(Debug, Serialize)]
pub struct AuthSettings {
    /// Login token TTL, in seconds.
    pub token_ttl: u64,
}

/// Cache settings.
#[derive(Debug, Serialize)]
pub struct CacheSettings {
    /// Maximum number of cached CEL programs.
    pub max_cel_items: u64,
    /// Maximum request body buffer size, in bytes.
    pub max_request_body_buffer: u64,
}

/// Request logging and gateway session settings.
#[derive(Debug, Serialize)]
pub struct RequestSettings {
    /// Whether raw request/response bodies are captured in `request_log_bodies`.
    pub log_data: bool,
    /// Gateway session route cache TTL, in seconds.
    pub session_ttl: u64,
}

/// Billing settings.
#[derive(Debug, Serialize)]
pub struct BillingSettings {
    /// Currency label of prices and quotas.
    pub currency: String,
}

/// Metrics endpoint settings.
#[derive(Debug, Serialize)]
pub struct MetricsSettings {
    /// Bearer token required by `/metrics`; empty disables the endpoint.
    pub token: String,
}

/// Settings accepted by `PUT /settings`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct SettingsReqData {
    /// Authentication settings.
    #[validate(nested)]
    pub auth: AuthSettingsPatch,
    /// Cache settings.
    #[validate(nested)]
    pub cache: CacheSettingsPatch,
    /// Request logging and gateway session settings.
    #[validate(nested)]
    pub request: RequestSettingsPatch,
    /// Billing settings.
    #[validate(nested)]
    pub billing: BillingSettingsPatch,
    /// Metrics endpoint settings.
    #[validate(nested)]
    pub metrics: MetricsSettingsPatch,
    /// Invalidate every service cache after applying the update.
    pub flush_cache: Option<bool>,
}

/// Update to the authentication settings.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct AuthSettingsPatch {
    /// Login token TTL, in seconds.
    #[validate(range(min = 60))]
    pub token_ttl: Option<u64>,
}

/// Update to the cache settings.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct CacheSettingsPatch {
    /// Maximum number of cached CEL programs.
    #[validate(range(min = 1))]
    pub max_cel_items: Option<u64>,
    /// Maximum request body buffer size, in bytes.
    pub max_request_body_buffer: Option<u64>,
}

/// Update to the request logging and gateway session settings.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct RequestSettingsPatch {
    /// Whether raw request/response bodies are captured in `request_log_bodies`.
    pub log_data: Option<bool>,
    /// Gateway session route cache TTL, in seconds.
    #[validate(range(min = 60))]
    pub session_ttl: Option<u64>,
}

/// Update to the billing settings.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct BillingSettingsPatch {
    /// Currency label of prices and quotas.
    #[validate(length(min = 1, max = 16))]
    pub currency: Option<String>,
}

/// Update to the metrics endpoint settings.
#[derive(Debug, Default, Validate, Deserialize)]
#[serde(default)]
pub struct MetricsSettingsPatch {
    /// Bearer token required by `/metrics`; an empty value disables the
    /// endpoint.
    pub token: Option<String>,
}
