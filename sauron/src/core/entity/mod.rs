use sea_orm::DeriveValueType;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use std::collections::BTreeMap;

pub mod router_policies;
pub mod settings;
pub mod upstream_llms;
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

/// Model schemas keyed by model id, stored as a JSON object in a string
/// column.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, DeriveValueType)]
#[serde(transparent)]
#[sea_orm(value_type = "String")]
pub struct ModelSchemas(pub BTreeMap<String, ModelSchema>);

impl std::fmt::Display for ModelSchemas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| std::fmt::Error)?;
        f.write_str(&json)
    }
}

impl std::str::FromStr for ModelSchemas {
    type Err = serde_json::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        serde_json::from_str(s)
    }
}
