use std::collections::{BTreeMap, HashMap};

use rmcp::{
    ServiceExt,
    model::Tool as RmcpTool,
    service::{ClientInitializeError, ServiceError},
    transport::{
        DynamicTransportError, StreamableHttpClientTransport,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;

use super::{
    UpstreamMcpSchemaReqData,
    service::{UpstreamMcpServiceError, header_map, validate_tools, validate_url},
};
use crate::core::{
    entity::upstream_mcps::{McpTool, McpTools, Model},
    schema_client, schema_client_with,
};

/// Fetch every tool exposed by a Streamable HTTP MCP server.
pub async fn fetch_tools(
    data: UpstreamMcpSchemaReqData,
) -> Result<McpTools, UpstreamMcpServiceError> {
    validate_url(&data.url)?;
    let headers = header_map(&data.headers)?;
    let client =
        schema_client().map_err(|err| UpstreamMcpServiceError::SchemaFailed(err.to_string()))?;
    fetch_tools_with_client(&data.url, headers, client).await
}

/// Fetch every tool from the stored upstream configuration.
pub(super) async fn fetch_tools_for(upstream: &Model) -> Result<McpTools, UpstreamMcpServiceError> {
    validate_url(&upstream.url)?;
    let headers = header_map(&upstream.headers)?;
    let client = schema_client_with(upstream.idle_timeout, upstream.timeout)
        .map_err(|err| UpstreamMcpServiceError::SchemaFailed(err.to_string()))?;
    fetch_tools_with_client(&upstream.url, headers, client).await
}

/// Fetch every tool from `url` with a prepared client and headers.
async fn fetch_tools_with_client(
    url: &str,
    headers: HashMap<reqwest::header::HeaderName, reqwest::header::HeaderValue>,
    client: reqwest::Client,
) -> Result<McpTools, UpstreamMcpServiceError> {
    let config = StreamableHttpClientTransportConfig::with_uri(url).custom_headers(headers);
    let transport = StreamableHttpClientTransport::with_client(client, config);
    let service = ().serve(transport).await.map_err(|err| {
        UpstreamMcpServiceError::SchemaFailed(format!(
            "initialize failed: {}",
            initialize_message(err)
        ))
    })?;
    let tools = service.peer().list_all_tools().await.map_err(|err| {
        UpstreamMcpServiceError::SchemaFailed(format!(
            "tools/list failed: {}",
            service_message(err)
        ))
    })?;
    let _ = service.cancel().await;

    let mut map = BTreeMap::new();
    for tool in tools {
        let (name, tool) = convert_tool(tool)?;
        if map.insert(name.clone(), tool).is_some() {
            return Err(UpstreamMcpServiceError::SchemaFailed(format!(
                "duplicate tool name `{name}`"
            )));
        }
    }
    let tools = McpTools(map);
    validate_tools(&tools)?;
    Ok(tools)
}

/// Format an rmcp transport error without its long generic type name.
fn transport_message(error: &DynamicTransportError) -> String {
    error.error.to_string()
}

/// Format a client initialization error without rmcp transport type names.
fn initialize_message(err: ClientInitializeError) -> String {
    match err {
        ClientInitializeError::TransportError { error, context } => {
            format!("{context}: {}", transport_message(&error))
        }
        ClientInitializeError::LegacyFallbackFailed { discover, fallback } => format!(
            "{}; legacy fallback failed: {}",
            initialize_message(*discover),
            initialize_message(*fallback)
        ),
        err => err.to_string(),
    }
}

/// Format a service error without rmcp transport type names.
fn service_message(err: ServiceError) -> String {
    match err {
        ServiceError::TransportSend(error) => transport_message(&error),
        err => err.to_string(),
    }
}

/// Convert an rmcp tool definition into the stored `McpTool` shape.
fn convert_tool(tool: RmcpTool) -> Result<(String, McpTool), UpstreamMcpServiceError> {
    let mut value = serde_json::to_value(tool)
        .map_err(|err| UpstreamMcpServiceError::SchemaFailed(err.to_string()))?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| UpstreamMcpServiceError::SchemaFailed("tool without a name".to_owned()))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("name");
    }
    let tool = serde_json::from_value(value)
        .map_err(|err| UpstreamMcpServiceError::SchemaFailed(err.to_string()))?;
    Ok((name, tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rmcp_errors_omit_transport_type_names() {
        let error = DynamicTransportError::from_parts(
            "rmcp::transport::worker::WorkerTransport<...>",
            std::any::TypeId::of::<()>(),
            Box::new(std::io::Error::other("boom")),
        );
        assert_eq!(transport_message(&error), "boom");

        let error = ClientInitializeError::TransportError {
            error,
            context: "send initialize request".into(),
        };
        assert_eq!(initialize_message(error), "send initialize request: boom");
    }

    #[test]
    fn converts_rmcp_tools_to_mcp_tools() {
        let value = serde_json::json!({
            "name": "read_file",
            "title": "Read file",
            "description": "Read a file",
            "inputSchema": {"type": "object"},
        });
        let tool: RmcpTool = serde_json::from_value(value).unwrap();
        let (name, tool) = convert_tool(tool).unwrap();

        assert_eq!(name, "read_file");
        assert_eq!(tool.description.as_deref(), Some("Read a file"));
        assert_eq!(
            tool.input_schema,
            Some(serde_json::json!({"type": "object"}))
        );
        assert_eq!(tool.extra["title"], serde_json::json!("Read file"));
        assert!(!tool.disable);
    }
}
