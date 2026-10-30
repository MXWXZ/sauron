use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, macros::partial_entity};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::{
    ModelSchemas,
    upstream_llms::{self, Provider},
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

/// Upstream LLM returned to the frontend.
#[partial_entity(upstream_llms::Model)]
#[derive(Debug, Serialize)]
pub struct UpstreamLlmRespData {
    pub id: HyUuid,
    pub name: String,
    pub provider: Provider,
    pub base_url: String,
    pub api_key: String,
    pub enable: bool,
    /// Error of the most recent test, `None` when it succeeded.
    pub last_error: Option<String>,
    /// Model schemas supported by the upstream.
    pub model_schema: ModelSchemas,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Upstream LLM list item returned to the frontend.
///
/// Omits `base_url`, `api_key` and `model_schema`; only the model ids (the
/// keys of `model_schema`) are returned, as `models`.
#[derive(Debug, Serialize)]
pub struct UpstreamLlmListRespData {
    pub id: HyUuid,
    pub name: String,
    pub provider: Provider,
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
            provider: val.provider,
            models: val.model_schema.0.keys().cloned().collect(),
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
    /// Substring matched against the upstream LLM name.
    pub q: Option<String>,
    /// Keep only upstream LLMs whose provider matches any of the given
    /// `provider[]` parameters, e.g.
    /// `?provider[]=openai&provider[]=anthropic`.
    pub provider: Option<Vec<Provider>>,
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

/// Upstream LLM accepted by `POST /upstream-llms`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmCreateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: String,
    pub provider: Provider,
    /// Model schemas supported by the upstream.
    pub model_schema: ModelSchemas,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: String,
    /// API key; may be empty.
    pub api_key: String,
}

/// Upstream LLM fields accepted by `PATCH /upstream-llms/{id}`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct UpstreamLlmUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: Option<String>,
    pub provider: Option<Provider>,
    /// Model schemas supported by the upstream.
    pub model_schema: Option<ModelSchemas>,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: Option<String>,
    /// API key; may be empty.
    pub api_key: Option<String>,
    pub enable: Option<bool>,
}
