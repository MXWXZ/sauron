use std::collections::BTreeMap;

use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// HTTP headers sent to an upstream MCP server, stored as a string key-value
/// JSON object.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
#[serde(transparent)]
pub struct Headers(pub BTreeMap<String, String>);

/// One discovered MCP tool.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Input schema supplied by the frontend; `inputSchema` is accepted as an
    /// alias so raw `tools/list` entries can be passed through.
    #[serde(
        default,
        alias = "inputSchema",
        skip_serializing_if = "Option::is_none"
    )]
    pub input_schema: Option<Value>,
    /// Remaining `tools/list` fields, preserved as-is.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Discovered MCP tools keyed by tool name, stored as a JSON object in a
/// `jsonb` column.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
#[serde(transparent)]
pub struct McpTools(pub BTreeMap<String, McpTool>);

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "upstream_mcps")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// MCP Streamable HTTP endpoint URL.
    pub url: String,
    /// Headers sent with every request, e.g. `Authorization`.
    #[sea_orm(column_type = "JsonBinary")]
    pub headers: Headers,
    /// Discovered tools and their schemas.
    #[sea_orm(column_type = "JsonBinary")]
    pub tools: McpTools,
    /// Maximum idle time between two response chunks, in seconds.
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    pub timeout: i32,
    pub enable: bool,
    /// First unresolved upstream request or tool discovery error.
    pub last_error: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_serialize_as_a_map_keyed_by_name() {
        let tools = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool {
                description: Some("Read a file".to_owned()),
                input_schema: Some(serde_json::json!({"type": "object"})),
                ..Default::default()
            },
        )]));

        let value = serde_json::to_value(&tools).unwrap();
        assert!(value["read_file"].get("disable").is_none());
        assert_eq!(
            value["read_file"]["description"],
            serde_json::json!("Read a file")
        );
        assert_eq!(
            value["read_file"]["input_schema"],
            serde_json::json!({"type": "object"})
        );
        assert_eq!(serde_json::from_value::<McpTools>(value).unwrap(), tools);
    }

    #[test]
    fn accepts_camel_case_input_schema() {
        let tool: McpTool = serde_json::from_value(serde_json::json!({
            "inputSchema": {"type": "object"},
        }))
        .unwrap();
        assert_eq!(
            tool.input_schema,
            Some(serde_json::json!({"type": "object"}))
        );
    }
}
