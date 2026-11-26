use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::{
    UPSTREAM_MAX_LEN as MAX_LEN, UPSTREAM_URL_MAX_LEN as MAX_URL_LEN,
    entity::upstream_mcps::{self, Headers, McpTools},
};

pub mod api;
mod repo;
mod schema;
pub mod service;

/// Tool entry of an upstream MCP list item.
#[derive(Debug, Serialize)]
pub struct UpstreamMcpToolListRespData {
    pub name: String,
    /// Whether the tool is blacklisted.
    pub disable: bool,
}

/// Upstream MCP list item: omits headers and timeouts, and reduces `tools` to
/// names and blacklist flags.
#[derive(Debug, Serialize)]
pub struct UpstreamMcpListRespData {
    pub id: HyUuid,
    pub name: String,
    pub url: String,
    pub tools: Vec<UpstreamMcpToolListRespData>,
    pub enable: bool,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<upstream_mcps::Model> for UpstreamMcpListRespData {
    fn from(mcp: upstream_mcps::Model) -> Self {
        Self {
            id: mcp.id,
            name: mcp.name,
            url: mcp.url,
            tools: mcp
                .tools
                .0
                .into_iter()
                .map(|(name, tool)| UpstreamMcpToolListRespData {
                    name,
                    disable: tool.disable,
                })
                .collect(),
            enable: mcp.enable,
            last_error: mcp.last_error,
            created_at: mcp.created_at,
            updated_at: mcp.updated_at,
        }
    }
}

/// Upstream MCP detail with the full tool schemas.
#[derive(Debug, Serialize)]
pub struct UpstreamMcpRespData {
    #[serde(flatten)]
    pub mcp: upstream_mcps::Model,
}

impl From<upstream_mcps::Model> for UpstreamMcpRespData {
    fn from(mcp: upstream_mcps::Model) -> Self {
        Self { mcp }
    }
}

/// Optional filters accepted by `GET /upstream-mcps`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamMcpListQuery {
    /// Case-insensitive substring matched against the name, id or tool name.
    pub q: Option<String>,
    /// Keep only upstreams whose enable state matches any `enable[]` parameter.
    pub enable: Option<Vec<bool>>,
    /// Sort expression such as `created_at`/`-created_at` or `name`/`-name`;
    /// unknown fields are ignored.
    pub sort: Option<String>,
}

/// Batch delete payload accepted by `POST /upstream-mcps/batch-delete`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamMcpBatchDeleteReqData {
    #[validate(length(min = 1))]
    pub ids: Vec<HyUuid>,
}

/// Upstream MCP accepted by `POST /upstream-mcps`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamMcpCreateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: String,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub url: String,
    /// Headers sent with every request, e.g. `Authorization`.
    #[serde(default)]
    pub headers: Headers,
    /// Full tool schemas supplied by the frontend, keyed by tool name.
    pub tools: McpTools,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: i32,
}

/// Upstream MCP fields accepted by `PATCH /upstream-mcps/{id}`.
///
/// All fields are optional; omitted fields keep their current value.
#[derive(Debug, Default, PartialEq, Validate, Deserialize)]
pub struct UpstreamMcpUpdateReqData {
    #[validate(length(min = 1, max = MAX_LEN))]
    pub name: Option<String>,
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub url: Option<String>,
    /// Headers sent with every request, e.g. `Authorization`.
    pub headers: Option<Headers>,
    /// Full tool schemas replacing the cached tools, keyed by tool name.
    pub tools: Option<McpTools>,
    /// Maximum idle time between two response chunks, in seconds.
    #[validate(range(min = 1))]
    pub idle_timeout: Option<i32>,
    /// Total timeout of a request to the upstream, in seconds.
    #[validate(range(min = 1))]
    pub timeout: Option<i32>,
    pub enable: Option<bool>,
}

impl UpstreamMcpUpdateReqData {
    /// Whether this payload changes nothing.
    pub fn is_noop(&self) -> bool {
        self == &Self::default()
    }
}

/// Schema fetch payload accepted by `POST /upstream-mcps/schema`.
#[derive(Debug, Validate, Deserialize)]
pub struct UpstreamMcpSchemaReqData {
    #[validate(length(min = 1, max = MAX_URL_LEN))]
    pub url: String,
    /// Headers sent with every request, e.g. `Authorization`.
    #[serde(default)]
    pub headers: Headers,
}

/// Tool schemas returned by `POST /upstream-mcps/schema`.
#[derive(Debug, Serialize)]
pub struct UpstreamMcpSchemaRespData {
    pub tools: McpTools,
}

/// Outcome of testing an upstream MCP against its stored tool schema.
#[derive(Debug, Serialize)]
pub struct UpstreamMcpTestResult {
    /// Failure reason, `None` when the fetched schema matches the stored one.
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::core::entity::upstream_mcps::McpTool;

    #[test]
    fn list_response_omits_headers_timeouts_and_tool_schemas() {
        let model = upstream_mcps::Model {
            id: HyUuid::new(),
            name: "mcp".to_owned(),
            headers: Headers(BTreeMap::from([(
                "Authorization".to_owned(),
                "secret".to_owned(),
            )])),
            tools: McpTools(BTreeMap::from([(
                "read_file".to_owned(),
                McpTool {
                    description: Some("Read a file".to_owned()),
                    input_schema: Some(serde_json::json!({"type": "object"})),
                    ..Default::default()
                },
            )])),
            idle_timeout: 10,
            timeout: 60,
            ..Default::default()
        };

        let value = serde_json::to_value(UpstreamMcpListRespData::from(model)).unwrap();
        assert!(value.get("headers").is_none());
        assert!(value.get("idle_timeout").is_none());
        assert!(value.get("timeout").is_none());
        assert_eq!(
            value["tools"],
            serde_json::json!([{"name": "read_file", "disable": false}])
        );
    }
}
