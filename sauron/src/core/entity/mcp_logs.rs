use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "mcp_logs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub upstream_mcp_id: HyUuid,
    pub upstream_mcp_name: String,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    /// MCP session id, when the client uses one.
    pub session_id: Option<String>,
    pub tool_name: String,
    /// Upstream HTTP status code; `None` when no HTTP response was received.
    pub http_code: Option<i32>,
    /// JSON-RPC error code; `None` when the call did not fail at that layer.
    pub jsonrpc_code: Option<i32>,
    /// Value of `isError` in the tool result; `None` when there was no result.
    pub tool_is_error: Option<bool>,
    /// Error text of the failing layer.
    pub error: Option<String>,
    pub duration_ms: Option<i32>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
