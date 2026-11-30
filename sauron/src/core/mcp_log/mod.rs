use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::mcp_logs;

pub mod api;
mod repo;
pub mod service;

/// MCP log list item; omits the detail-only fields `session_id`, `client_ip`
/// and `user_agent`.
#[derive(Debug, Serialize)]
pub struct McpLogListRespData {
    pub id: HyUuid,
    pub upstream_mcp_id: HyUuid,
    pub upstream_mcp_name: String,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<mcp_logs::Model> for McpLogListRespData {
    fn from(log: mcp_logs::Model) -> Self {
        Self {
            id: log.id,
            upstream_mcp_id: log.upstream_mcp_id,
            upstream_mcp_name: log.upstream_mcp_name,
            virtual_key_id: log.virtual_key_id,
            virtual_key_name: log.virtual_key_name,
            tool_name: log.tool_name,
            http_code: log.http_code,
            jsonrpc_code: log.jsonrpc_code,
            tool_is_error: log.tool_is_error,
            error: log.error,
            duration_ms: log.duration_ms,
            created_at: log.created_at,
            updated_at: log.updated_at,
        }
    }
}

/// Optional filters accepted by `GET /mcp-logs`.
#[derive(Debug, Default, Deserialize, Validate)]
pub struct McpLogListQuery {
    /// Keep only logs of this upstream MCP.
    pub upstream_mcp_id: Option<HyUuid>,
    /// Keep only logs of this virtual key.
    pub virtual_key_id: Option<HyUuid>,
    /// Keep only logs whose tool name is in the list.
    pub tool_name: Option<Vec<String>>,
    /// Keep only logs considered errored (or successful when false).
    pub error: Option<bool>,
    /// Inclusive lower bound of the log creation time (RFC3339).
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound of the log creation time (RFC3339).
    pub to: Option<DateTime<Utc>>,
    /// Case-insensitive substring match on the session id.
    pub session_id: Option<String>,
    /// Case-insensitive substring match on the client IP.
    pub client_ip: Option<String>,
    /// `created_at`/`duration_ms` with an optional `-` prefix; default
    /// `-created_at`.
    pub sort: Option<String>,
}

impl McpLogListQuery {
    /// Normalize empty repeated filters to `None`.
    pub fn normalized(mut self) -> Self {
        self.tool_name = self.tool_name.filter(|values| !values.is_empty());
        self
    }
}

/// One MCP tool call log written by the forwarding gateway.
#[derive(Debug)]
pub struct McpLogCreate {
    pub upstream_mcp_id: HyUuid,
    pub upstream_mcp_name: String,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub session_id: Option<String>,
    pub tool_name: String,
    pub http_code: Option<i32>,
    pub jsonrpc_code: Option<i32>,
    pub tool_is_error: Option<bool>,
    pub error: Option<String>,
    pub duration_ms: Option<i32>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_response_omits_session_ip_and_user_agent() {
        let log = mcp_logs::Model {
            id: HyUuid::new(),
            upstream_mcp_name: "mcp".to_owned(),
            virtual_key_name: "vk".to_owned(),
            tool_name: "read_file".to_owned(),
            session_id: Some("session".to_owned()),
            client_ip: Some("127.0.0.1".to_owned()),
            user_agent: Some("agent".to_owned()),
            ..Default::default()
        };

        let value = serde_json::to_value(McpLogListRespData::from(log)).unwrap();
        assert!(value.get("session_id").is_none());
        assert!(value.get("client_ip").is_none());
        assert!(value.get("user_agent").is_none());
        assert_eq!(value["upstream_mcp_name"], serde_json::json!("mcp"));
        assert_eq!(value["tool_name"], serde_json::json!("read_file"));
    }
}
