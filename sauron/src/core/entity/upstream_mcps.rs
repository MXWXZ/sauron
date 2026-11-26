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
///
/// Every tool is enabled by default; `disable` is the blacklist flag.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    /// Whether the tool is excluded from the exposed tool list and rejected
    /// on call.
    #[serde(default)]
    pub disable: bool,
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

impl McpTools {
    /// Whether both maps contain the same tool definitions, ignoring the
    /// blacklist `disable` flag.
    pub fn same_schema(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().all(|(name, tool)| {
                other.0.get(name).is_some_and(|other| {
                    tool.description == other.description
                        && tool.input_schema == other.input_schema
                        && tool.extra == other.extra
                })
            })
    }
}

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
    /// Discovered tools and their blacklist flags.
    #[sea_orm(column_type = "JsonBinary")]
    pub tools: McpTools,
    /// Maximum idle time between two response chunks, in seconds.
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    pub timeout: i32,
    pub enable: bool,
    /// Error of the most recent upstream request or tool discovery.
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
        assert_eq!(value["read_file"]["disable"], serde_json::json!(false));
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
    fn tools_are_enabled_by_default() {
        let tool: McpTool = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!tool.disable);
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

    #[test]
    fn same_schema_ignores_the_disable_flag() {
        let tool = McpTool {
            description: Some("Read a file".to_owned()),
            input_schema: Some(serde_json::json!({"type": "object"})),
            ..Default::default()
        };
        let enabled = McpTools(BTreeMap::from([("read_file".to_owned(), tool.clone())]));
        let disabled = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool {
                disable: true,
                ..tool.clone()
            },
        )]));
        assert!(enabled.same_schema(&disabled));

        let changed = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool {
                description: Some("Changed".to_owned()),
                ..tool.clone()
            },
        )]));
        assert!(!enabled.same_schema(&changed));

        let renamed = McpTools(BTreeMap::from([("write_file".to_owned(), tool)]));
        assert!(!enabled.same_schema(&renamed));
    }
}
