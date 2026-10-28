use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use std::collections::BTreeMap;

/// Upstream LLM provider API flavor.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
#[sea_orm(
    rs_type = "String",
    db_type = "String(StringLen::N(64))",
    rename_all = "lowercase"
)]
pub enum Provider {
    /// OpenAI-compatible API.
    #[default]
    OpenAI,
    /// Anthropic API.
    Anthropic,
}

/// One entry of an upstream model schema.
///
/// `id` identifies the model; every other key is optional and may hold any
/// JSON value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelSchema {
    pub id: String,
    #[serde(flatten)]
    pub extra: Map<String, serde_json::Value>,
}

/// Model schemas of an upstream LLM, stored as a JSON object in a string
/// column and keyed by model id.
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

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel)]
#[sea_orm(table_name = "upstream_llms")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// Adapter type.
    pub provider: Provider,
    /// Upstream endpoint base URL.
    pub base_url: String,
    pub api_key: String,
    pub enable: bool,
    pub last_error: Option<String>,
    /// Model schemas supported by the upstream.
    pub model_schema: ModelSchemas,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
