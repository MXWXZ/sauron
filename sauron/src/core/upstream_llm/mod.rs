use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::{
    UPSTREAM_MAX_LEN as MAX_LEN, UPSTREAM_URL_MAX_LEN as MAX_URL_LEN,
    entity::{
        ModelSchemas,
        billing::{Pricing, Quota, QuotaRespData, QuotaUsage},
        upstream_llms::{self, Endpoint, Endpoints, ModelEndpoints},
    },
    upstream_health::UpstreamHealth,
    upstream_limit,
};

pub mod api;
mod repo;
mod schema;
pub mod service;

/// Expected answer of the upstream test.
const TEST_EXPECTED: &str = "LLM_TEST_OK";
/// Output token cap of the upstream test request.
const TEST_MAX_TOKENS: u64 = 1024;

/// Quota cooldown fields returned to the frontend.
#[derive(Debug, Serialize)]
pub struct UpstreamLimitRespData {
    pub limit_cooldown_until: Option<DateTime<Utc>>,
    pub limit_reason: Option<String>,
}

impl From<upstream_limit::LimitState> for UpstreamLimitRespData {
    fn from(state: upstream_limit::LimitState) -> Self {
        Self {
            limit_cooldown_until: state.cooldown_until,
            limit_reason: state.reason,
        }
    }
}

/// Upstream LLM list item: omits credentials, bases, pricing, retry settings,
/// `model_endpoints` and `updated_at`, and returns only the model ids
/// (`models`). `quota` is merged with current usage.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmListRespData {
    pub id: HyUuid,
    pub name: String,
    /// Gateway endpoints supported by the upstream.
    pub endpoints: Endpoints,
    /// Model ids supported by the upstream.
    pub models: Vec<String>,
    pub enable: bool,
    /// Error of the most recent upstream request or test.
    pub last_error: Option<String>,
    /// Current cache-only breaker state.
    #[serde(flatten)]
    pub health: UpstreamHealth,
    /// Current cache-only quota cooldown.
    #[serde(flatten)]
    pub limit: UpstreamLimitRespData,
    /// Quota configuration merged with the current usage.
    pub quota: QuotaRespData,
    pub created_at: DateTime<Utc>,
}

impl UpstreamLlmListRespData {
    pub fn new(
        upstream: upstream_llms::Model,
        health: UpstreamHealth,
        limit: upstream_limit::LimitState,
        quota_usage: QuotaUsage,
    ) -> Self {
        let quota = QuotaRespData::new(&upstream.quota, &quota_usage);
        Self {
            id: upstream.id,
            name: upstream.name,
            endpoints: upstream.endpoints,
            models: upstream
                .model_schema
                .0
                .values()
                .map(|schema| schema.id.clone())
                .collect(),
            enable: upstream.enable,
            last_error: upstream.last_error,
            health,
            limit: limit.into(),
            quota,
            created_at: upstream.created_at,
        }
    }
}

/// Upstream LLM detail with quota merged into current usage plus the
/// cache-only breaker and quota cooldown state.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmRespData {
    pub id: HyUuid,
    pub name: String,
    /// Gateway endpoints supported by the upstream by default.
    pub endpoints: Endpoints,
    /// Per-model endpoint overrides; models absent here use `endpoints`.
    pub model_endpoints: ModelEndpoints,
    /// Base URL of the OpenAI-compatible endpoints.
    pub openai_base: String,
    /// Base URL of the Anthropic-compatible `messages` endpoint.
    pub anthropic_base: String,
    pub api_key: String,
    /// Maximum idle time between two response chunks, in seconds.
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    pub timeout: i32,
    /// Concurrency limit passed to the scheduler; `0` means unlimited.
    pub max_concurrency: i32,
    /// Per-model pricing configuration.
    pub pricing: Pricing,
    /// Quota configuration merged with the current usage.
    pub quota: QuotaRespData,
    /// Consecutive failed upstream requests allowed before cooldown.
    pub max_retry: i32,
    /// Maximum exponential cooldown, in seconds.
    pub max_cooldown: i32,
    pub enable: bool,
    pub last_error: Option<String>,
    /// Model schemas supported by the upstream.
    pub model_schema: ModelSchemas,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Current cache-only breaker state.
    #[serde(flatten)]
    pub health: UpstreamHealth,
    /// Current cache-only quota cooldown.
    #[serde(flatten)]
    pub limit: UpstreamLimitRespData,
}

impl UpstreamLlmRespData {
    pub fn new(
        upstream: upstream_llms::Model,
        health: UpstreamHealth,
        limit: upstream_limit::LimitState,
        quota_usage: QuotaUsage,
    ) -> Self {
        let quota = QuotaRespData::new(&upstream.quota, &quota_usage);
        Self {
            id: upstream.id,
            name: upstream.name,
            endpoints: upstream.endpoints,
            model_endpoints: upstream.model_endpoints,
            openai_base: upstream.openai_base,
            anthropic_base: upstream.anthropic_base,
            api_key: upstream.api_key,
            idle_timeout: upstream.idle_timeout,
            timeout: upstream.timeout,
            max_concurrency: upstream.max_concurrency,
            pricing: upstream.pricing,
            quota,
            max_retry: upstream.max_retry,
            max_cooldown: upstream.max_cooldown,
            enable: upstream.enable,
            last_error: upstream.last_error,
            model_schema: upstream.model_schema,
            created_at: upstream.created_at,
            updated_at: upstream.updated_at,
            health,
            limit: limit.into(),
        }
    }
}

/// Optional filters accepted by `GET /upstream-llms`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmListQuery {
    /// Case-insensitive substring matched against the upstream LLM name or
    /// its model ids.
    pub q: Option<String>,
    /// Keep only upstreams declaring any `endpoint[]` parameter.
    pub endpoint: Option<Vec<Endpoint>>,
    /// Keep only upstreams whose enable state matches any `enable[]` parameter.
    pub enable: Option<Vec<bool>>,
    /// Sort expression such as `created_at`/`-created_at`; unknown fields are
    /// ignored.
    pub sort: Option<String>,
}

/// Batch delete payload accepted by `POST /upstream-llms/batch-delete`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmBatchDeleteReqData {
    #[validate(length(min = 1))]
    pub ids: Vec<HyUuid>,
}

/// Upstream LLM test payload accepted by `POST /upstream-llms/{id}/test`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmTestReqData {
    /// Model id to test, as a key of the upstream model schemas.
    #[validate(length(min = 1, max = MAX_LEN))]
    pub model: String,
}

/// Outcome of testing one declared endpoint.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmTestResult {
    pub endpoint: Endpoint,
    /// Failure reason, `None` when the endpoint answered as expected.
    pub error: Option<String>,
}

/// Upstream LLM accepted by `POST /upstream-llms`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmCreateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    #[validate(custom(function = "crate::core::validate_upstream_name"))]
    pub name: String,
    /// Gateway endpoints supported by the upstream by default.
    pub endpoints: Endpoints,
    /// Per-model endpoint overrides; models absent here use `endpoints`.
    #[serde(default)]
    pub model_endpoints: ModelEndpoints,
    /// Model schemas supported by the upstream.
    #[validate(custom(function = "crate::core::validate_model_schema"))]
    pub model_schema: ModelSchemas,
    /// Base URL of the OpenAI-compatible endpoints (`chat/completions` and
    /// `responses`); required when an OpenAI endpoint is declared.
    #[serde(default)]
    #[validate(length(max = MAX_URL_LEN))]
    pub openai_base: String,
    /// Base URL of the Anthropic-compatible `messages` endpoint; required when
    /// `anthropic.messages` is declared.
    #[serde(default)]
    #[validate(length(max = MAX_URL_LEN))]
    pub anthropic_base: String,
    /// API key; may be empty.
    pub api_key: String,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: i32,
    /// Concurrency limit passed to the scheduler; `0` means unlimited.
    #[validate(range(min = 0))]
    pub max_concurrency: Option<i32>,
    /// Per-model prices, entered by the user.
    #[validate(nested)]
    pub pricing: Option<Pricing>,
    /// Daily and monthly spending limits.
    #[validate(nested)]
    pub quota: Option<Quota>,
    /// Consecutive failed upstream requests allowed before cooldown.
    #[validate(range(min = 0))]
    pub max_retry: i32,
    /// Maximum exponential cooldown, in seconds.
    #[validate(range(min = 1))]
    pub max_cooldown: i32,
}

/// Upstream LLM fields accepted by `PATCH /upstream-llms/{id}`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct UpstreamLlmUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    #[validate(custom(function = "crate::core::validate_upstream_name"))]
    pub name: Option<String>,
    /// Gateway endpoints supported by the upstream by default.
    pub endpoints: Option<Endpoints>,
    /// Per-model endpoint overrides; omitted keeps the current value.
    pub model_endpoints: Option<ModelEndpoints>,
    /// Model schemas supported by the upstream.
    #[validate(custom(function = "crate::core::validate_model_schema"))]
    pub model_schema: Option<ModelSchemas>,
    /// Base URL of the OpenAI-compatible endpoints (`chat/completions` and
    /// `responses`).
    #[validate(length(max = MAX_URL_LEN))]
    pub openai_base: Option<String>,
    /// Base URL of the Anthropic-compatible `messages` endpoint.
    #[validate(length(max = MAX_URL_LEN))]
    pub anthropic_base: Option<String>,
    /// API key; may be empty.
    pub api_key: Option<String>,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: Option<i32>,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: Option<i32>,
    /// Concurrency limit passed to the scheduler; `0` means unlimited.
    #[validate(range(min = 0))]
    pub max_concurrency: Option<i32>,
    /// Per-model prices, entered by the user.
    #[validate(nested)]
    pub pricing: Option<Pricing>,
    /// Daily and monthly spending limits.
    #[validate(nested)]
    pub quota: Option<Quota>,
    /// Consecutive failed upstream requests allowed before cooldown.
    #[validate(range(min = 0))]
    pub max_retry: Option<i32>,
    /// Maximum exponential cooldown, in seconds.
    #[validate(range(min = 1))]
    pub max_cooldown: Option<i32>,
    pub enable: Option<bool>,
}

impl UpstreamLlmUpdateReqData {
    /// Whether this payload changes nothing.
    pub fn is_noop(&self) -> bool {
        self == &Self::default()
    }

    /// Whether this payload changes endpoint configuration that must be
    /// validated against the stored row.
    fn touches_endpoint_config(&self) -> bool {
        self.endpoints.is_some()
            || self.model_endpoints.is_some()
            || self.model_schema.is_some()
            || self.openai_base.is_some()
            || self.anthropic_base.is_some()
    }
}

/// Schema fetch payload accepted by `POST /upstream-llms/schema`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmSchemaReqData {
    /// Full URL of the upstream model-list endpoint.
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub url: String,
    /// API key; may be empty.
    #[serde(default)]
    pub api_key: String,
}

/// Model schemas returned by `POST /upstream-llms/schema`.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmSchemaRespData {
    pub model_schema: ModelSchemas,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_data(pricing: serde_json::Value) -> UpstreamLlmCreateReqData {
        serde_json::from_value(serde_json::json!({
            "name": "upstream",
            "endpoints": ["openai.chat_completions"],
            "model_schema": {"m": {"id": "m"}},
            "openai_base": "https://example.com",
            "anthropic_base": "",
            "api_key": "",
            "idle_timeout": 1,
            "timeout": 1,
            "max_retry": 0,
            "max_cooldown": 1,
            "pricing": pricing,
        }))
        .unwrap()
    }

    #[test]
    fn nested_pricing_validation_runs() {
        let valid = create_data(serde_json::json!({
            "models": {"m": {"input": "1", "output": "2"}}
        }));
        assert!(valid.validate().is_ok());

        let invalid = create_data(serde_json::json!({
            "models": {"m": {
                "input": "1",
                "output": "2",
                "periods": [{"start": "24:00", "end": "01:00"}]
            }}
        }));
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn names_must_not_contain_dots() {
        let mut data = create_data(serde_json::json!(null));
        data.name = "dot.name".to_owned();
        assert!(data.validate().is_err());

        let update: UpstreamLlmUpdateReqData =
            serde_json::from_value(serde_json::json!({"name": "dot.name"})).unwrap();
        assert!(update.validate().is_err());
        let update: UpstreamLlmUpdateReqData =
            serde_json::from_value(serde_json::json!({"name": "no-dot"})).unwrap();
        assert!(update.validate().is_ok());
    }
}
