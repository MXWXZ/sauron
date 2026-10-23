use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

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

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, Default, DeriveEntityModel)]
#[sea_orm(table_name = "upstream_llms")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// Adapter type.
    pub provider: Provider,
    /// Upstream model id.
    pub model: String,
    /// Upstream endpoint base URL.
    pub base_url: String,
    pub api_key: String,
    pub enable: bool,
    /// Maximum number of concurrent requests allowed for the upstream.
    pub max_concurrent: Option<u32>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
