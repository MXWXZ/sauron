use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::{
    ModelSchemas,
    upstream_llms::{self, Endpoint, Endpoints},
};

pub mod api;
mod repo;
pub mod service;

/// Maximum length of an upstream LLM name or model id, in characters.
const MAX_LEN: u64 = 256;
/// Maximum length of an upstream base URL, in characters.
const MAX_URL_LEN: u64 = 2048;
/// Expected answer of the upstream test.
const TEST_EXPECTED: &str = "LLM_TEST_OK";
/// Output token cap of the upstream test request.
const TEST_MAX_TOKENS: u64 = 1024;
/// `anthropic-version` header of the upstream test request.
const TEST_ANTHROPIC_VERSION: &str = "2023-06-01";

/// Upstream LLM list item returned to the frontend.
///
/// Omits `base_url`, `api_key` and `model_schema`; only the model ids (the
/// keys of `model_schema`) are returned, as `models`.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmListRespData {
    pub id: HyUuid,
    pub name: String,
    /// Gateway endpoints supported by the upstream.
    pub endpoints: Endpoints,
    /// Model ids supported by the upstream.
    pub models: Vec<String>,
    pub enable: bool,
    /// Error of the most recent test, `None` when it succeeded.
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<upstream_llms::Model> for UpstreamLlmListRespData {
    fn from(val: upstream_llms::Model) -> Self {
        Self {
            id: val.id,
            name: val.name,
            endpoints: val.endpoints,
            models: val
                .model_schema
                .0
                .values()
                .map(|schema| schema.id.clone())
                .collect(),
            enable: val.enable,
            last_error: val.last_error,
            created_at: val.created_at,
            updated_at: val.updated_at,
        }
    }
}

/// Optional filters accepted by `GET /upstream-llms`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmListQuery {
    /// Case-insensitive substring matched against the upstream LLM name or
    /// its model ids.
    pub q: Option<String>,
    /// Keep only upstream LLMs declaring any of the given `endpoint[]`
    /// parameters, e.g. `?endpoint[]=openai.chat_completions`.
    pub endpoint: Option<Vec<Endpoint>>,
    /// Keep only upstream LLMs whose enable state matches any of the given
    /// `enable[]` parameters, e.g. `?enable[]=true&enable[]=false`.
    pub enable: Option<Vec<bool>>,
    /// Sort expression, e.g. `created_at`, `+created_at` or `-created_at`.
    /// Unknown fields are ignored.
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
    pub name: String,
    /// Gateway endpoints supported by the upstream.
    pub endpoints: Endpoints,
    /// Model schemas supported by the upstream.
    #[validate(custom(function = "crate::core::validate_model_schema"))]
    pub model_schema: ModelSchemas,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: String,
    /// API key; may be empty.
    pub api_key: String,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: i32,
}

/// Upstream LLM fields accepted by `PATCH /upstream-llms/{id}`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct UpstreamLlmUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: Option<String>,
    /// Gateway endpoints supported by the upstream.
    pub endpoints: Option<Endpoints>,
    /// Model schemas supported by the upstream.
    #[validate(custom(function = "crate::core::validate_model_schema"))]
    pub model_schema: Option<ModelSchemas>,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: Option<String>,
    /// API key; may be empty.
    pub api_key: Option<String>,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: Option<i32>,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: Option<i32>,
    pub enable: Option<bool>,
}
