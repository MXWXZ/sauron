use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, macros::partial_entity};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::{ModelSchemas, router_policies};

pub mod api;
mod repo;
pub mod service;

/// Maximum length of a router policy name, in characters.
const MAX_LEN: u64 = 256;

/// Router policy returned to the frontend.
#[partial_entity(router_policies::Model)]
#[derive(Debug, Serialize)]
pub struct RouterPolicyRespData {
    pub id: HyUuid,
    pub name: String,
    pub priority: i32,
    /// Model schemas supported by the policy.
    pub model_schema: ModelSchemas,
    pub condition: String,
    pub policy: String,
    pub enable: bool,
    /// Error of the most recent evaluation, `None` when it succeeded.
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Router policy list item returned to the frontend.
///
/// Omits `model_schema`; only the model ids (the keys of `model_schema`) are
/// returned, as `models`.
#[derive(Debug, Serialize)]
pub struct RouterPolicyListRespData {
    pub id: HyUuid,
    pub name: String,
    pub priority: i32,
    /// Model ids supported by the policy.
    pub models: Vec<String>,
    pub condition: String,
    pub policy: String,
    pub enable: bool,
    /// Error of the most recent evaluation, `None` when it succeeded.
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<router_policies::Model> for RouterPolicyListRespData {
    fn from(val: router_policies::Model) -> Self {
        Self {
            id: val.id,
            name: val.name,
            priority: val.priority,
            models: val.model_schema.0.keys().cloned().collect(),
            condition: val.condition,
            policy: val.policy,
            enable: val.enable,
            last_error: val.last_error,
            created_at: val.created_at,
            updated_at: val.updated_at,
        }
    }
}

impl RouterPolicyListRespData {
    /// Convert router policy models into list response items.
    pub fn from_models(models: Vec<router_policies::Model>) -> Vec<Self> {
        models.into_iter().map(Self::from).collect()
    }
}

/// Optional filters accepted by `GET /router-policies`.
#[derive(Debug, Validate, Deserialize)]
pub struct RouterPolicyListQuery {
    /// Substring matched against the router policy name.
    pub q: Option<String>,
    /// Keep only policies whose enable state matches any of the given
    /// `enable[]` parameters, e.g. `?enable[]=true&enable[]=false`.
    pub enable: Option<Vec<bool>>,
    /// Sort expression, e.g. `priority`, `-priority` or `created_at`.
    /// Unknown fields are ignored.
    pub sort: Option<String>,
}

/// Router policy accepted by `POST /router-policies`.
#[derive(Debug, Validate, Deserialize)]
pub struct RouterPolicyCreateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: String,
    /// Evaluation priority.
    pub priority: i32,
    /// Model schemas supported by the policy; defaults to an empty map.
    #[serde(default)]
    pub model_schema: ModelSchemas,
    /// CEL condition expression.
    #[validate(length(min = 1))]
    pub condition: String,
    /// CEL policy expression.
    #[validate(length(min = 1))]
    pub policy: String,
}

/// Batch delete payload accepted by `POST /router-policies/batch-delete`.
#[derive(Debug, Validate, Deserialize)]
pub struct RouterPolicyBatchDeleteReqData {
    #[validate(length(min = 1))]
    pub ids: Vec<HyUuid>,
}

/// CEL expression accepted by `POST /router-policies/check-cel`.
#[derive(Debug, Validate, Deserialize)]
pub struct RouterPolicyCheckCelReqData {
    /// CEL expression to check.
    pub expr: String,
}

/// Router policy fields accepted by `PATCH /router-policies/{id}`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct RouterPolicyUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: Option<String>,
    pub priority: Option<i32>,
    /// Model schemas supported by the policy.
    pub model_schema: Option<ModelSchemas>,
    /// CEL condition expression.
    #[validate(length(min = 1))]
    pub condition: Option<String>,
    /// CEL policy expression.
    #[validate(length(min = 1))]
    pub policy: Option<String>,
    pub enable: Option<bool>,
}
