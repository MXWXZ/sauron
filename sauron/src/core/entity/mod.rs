use sea_orm::FromJsonQueryResult;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use std::collections::BTreeMap;

pub mod billing;
pub mod mcp_logs;
pub mod request_log_bodies;
pub mod request_logs;
pub mod router_policies;
pub mod scheduler_samples;
pub mod settings;
pub mod upstream_llms;
pub mod upstream_mcps;
pub mod usage_counters;
pub mod virtual_key_mcp_tools;
pub mod virtual_key_router_policies;
pub mod virtual_keys;

/// One entry of an upstream or router policy model schema.
///
/// `id` identifies the model; every other key is optional and may hold any
/// JSON value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelSchema {
    pub id: String,
    #[serde(flatten)]
    pub extra: Map<String, serde_json::Value>,
}

/// Model schemas keyed by model id, stored as a JSON object in a `jsonb`
/// column.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
#[serde(transparent)]
pub struct ModelSchemas(pub BTreeMap<String, ModelSchema>);
