use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, Default, DeriveEntityModel)]
#[sea_orm(table_name = "virtual_key_mcp_tools")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    /// Authorized virtual key.
    pub virtual_key_id: HyUuid,
    /// Upstream MCP exposing the tool.
    pub upstream_mcp_id: HyUuid,
    /// Tool name as returned by `tools/list`.
    pub tool_name: String,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
