use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, macros::partial_entity};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::upstream_llms::{self, Provider};

pub mod api;
mod repo;
pub mod service;

/// Maximum length of an upstream LLM name or model id, in characters.
const MAX_LEN: u64 = 256;
/// Maximum length of an upstream base URL, in characters.
const MAX_URL_LEN: u64 = 2048;

/// Upstream LLM returned to the frontend.
#[partial_entity(upstream_llms::Model)]
#[derive(Debug, Serialize)]
pub struct UpstreamLlmRespData {
    pub id: HyUuid,
    pub name: String,
    pub provider: Provider,
    pub model: String,
    pub base_url: String,
    pub api_key: String,
    pub enable: bool,
    pub max_concurrent: Option<u32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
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

/// Upstream LLM accepted by `POST /upstream-llms`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamLlmCreateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: String,
    pub provider: Provider,
    #[validate(length(min = 1, max = MAX_LEN))]
    pub model: String,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: String,
    #[validate(length(min = 1))]
    pub api_key: String,
    pub max_concurrent: Option<u32>,
}

/// Upstream LLM fields accepted by `PATCH /upstream-llms/{id}`.
///
/// All fields are optional; omitted fields keep their current value, while
/// `max_concurrent` accepts `null` to clear it.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct UpstreamLlmUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: Option<String>,
    pub provider: Option<Provider>,
    #[validate(length(min = 1, max = MAX_LEN))]
    pub model: Option<String>,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub base_url: Option<String>,
    #[validate(length(min = 1))]
    pub api_key: Option<String>,
    pub enable: Option<bool>,
    #[serde(default, with = "serde_with::rust::double_option")]
    pub max_concurrent: Option<Option<u32>>,
}
