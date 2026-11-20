use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

use super::ModelSchemas;

/// Upstream LLM provider API flavor.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
#[sea_orm(rs_type = "String", db_type = "Enum", enum_name = "llm_provider")]
pub enum Provider {
    /// OpenAI-compatible API.
    #[default]
    #[sea_orm(string_value = "openai")]
    OpenAI,
    /// Anthropic API.
    #[sea_orm(string_value = "anthropic")]
    Anthropic,
}

impl Provider {
    /// Lowercase provider name as stored in the database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAI => "openai",
            Self::Anthropic => "anthropic",
        }
    }
}

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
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
    /// Maximum idle time between two response chunks, in seconds.
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    pub timeout: i32,
    pub enable: bool,
    pub last_error: Option<String>,
    /// Model schemas supported by the upstream.
    #[sea_orm(column_type = "JsonBinary")]
    pub model_schema: ModelSchemas,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
