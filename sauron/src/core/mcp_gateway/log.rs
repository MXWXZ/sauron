use std::time::Instant;

use actix_cloud::{actix_web::rt::spawn, tracing::warn};
use actix_cloud_extra::HyUuid;
use sea_orm::DatabaseConnection;
use serde_json::Value;

use crate::core::{
    entity::upstream_mcps,
    mcp_log::{McpLogCreate, service::McpLogService},
    truncate_chars,
};

const MAX_TOOL_NAME_LEN: usize = 256;
const MAX_VIRTUAL_KEY_NAME_LEN: usize = 256;
const MAX_SESSION_ID_LEN: usize = 256;
const MAX_CLIENT_IP_LEN: usize = 64;
const MAX_USER_AGENT_LEN: usize = 512;
const MAX_ERROR_LEN: usize = 4096;

/// Request information copied into every tool call log.
pub(super) struct RequestMeta {
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub session_id: Option<String>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

/// State of one forwarded tool call, logged when the value is dropped.
pub(super) struct McpLogContext {
    db: DatabaseConnection,
    upstream_mcp_id: HyUuid,
    upstream_mcp_name: String,
    virtual_key_id: HyUuid,
    virtual_key_name: String,
    session_id: Option<String>,
    client_ip: Option<String>,
    user_agent: Option<String>,
    tool_name: String,
    started_at: Instant,
}

impl McpLogContext {
    pub(super) fn new(
        db: DatabaseConnection,
        upstream: &upstream_mcps::Model,
        meta: RequestMeta,
        tool_name: String,
        started_at: Instant,
    ) -> Self {
        Self {
            db,
            upstream_mcp_id: upstream.id,
            upstream_mcp_name: upstream.name.clone(),
            virtual_key_id: meta.virtual_key_id,
            virtual_key_name: truncate_chars(&meta.virtual_key_name, MAX_VIRTUAL_KEY_NAME_LEN),
            session_id: meta
                .session_id
                .map(|value| truncate_chars(&value, MAX_SESSION_ID_LEN)),
            client_ip: meta
                .client_ip
                .map(|value| truncate_chars(&value, MAX_CLIENT_IP_LEN)),
            user_agent: meta
                .user_agent
                .map(|value| truncate_chars(&value, MAX_USER_AGENT_LEN)),
            tool_name: truncate_chars(&tool_name, MAX_TOOL_NAME_LEN),
            started_at,
        }
    }

    /// Spawn a best-effort log write; the caller never waits for it.
    fn finish(
        self,
        http_code: Option<i32>,
        jsonrpc_code: Option<i32>,
        tool_is_error: Option<bool>,
        error: Option<String>,
    ) {
        let elapsed_ms = self.started_at.elapsed().as_millis();
        let data = McpLogCreate {
            upstream_mcp_id: self.upstream_mcp_id,
            upstream_mcp_name: self.upstream_mcp_name,
            virtual_key_id: self.virtual_key_id,
            virtual_key_name: self.virtual_key_name,
            session_id: self.session_id,
            tool_name: self.tool_name,
            http_code,
            jsonrpc_code,
            tool_is_error,
            error: error.map(|value| truncate_chars(&value, MAX_ERROR_LEN)),
            duration_ms: Some(i32::try_from(elapsed_ms).unwrap_or(i32::MAX)),
            client_ip: self.client_ip,
            user_agent: self.user_agent,
        };
        let db = self.db;
        drop(spawn(async move {
            if let Err(err) = McpLogService::new(&db).create(data).await {
                warn!(error = %err, "failed to create MCP log");
            }
        }));
    }
}

/// Fields extracted from a `tools/call` JSON-RPC response.
#[derive(Debug, Default, PartialEq)]
pub(super) struct ToolCallResult {
    jsonrpc_code: Option<i32>,
    tool_is_error: Option<bool>,
    error: Option<String>,
}

impl ToolCallResult {
    /// Apply a JSON-RPC response carrying the expected request id; returns
    /// whether the id matched.
    pub(super) fn observe(&mut self, value: &Value, expected_id: Option<&Value>) -> bool {
        let Some(expected_id) = expected_id else {
            return false;
        };
        let Some(object) = value.as_object() else {
            return false;
        };
        if object.get("id") != Some(expected_id) {
            return false;
        }
        if let Some(error) = object.get("error") {
            self.jsonrpc_code = error
                .get("code")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok());
            self.error = Some(
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("JSON-RPC error")
                    .to_owned(),
            );
        } else if let Some(result) = object.get("result") {
            // MCP defines a missing `isError` as false.
            self.tool_is_error = Some(
                result
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            );
        } else {
            self.error = Some("JSON-RPC response has no result or error".to_owned());
        }
        true
    }
}

/// Tool call log accumulated while its response is forwarded.
pub(super) struct ToolCallLog {
    context: Option<McpLogContext>,
    expected_id: Option<Value>,
    http_code: Option<i32>,
    result: ToolCallResult,
    observed: bool,
    logged: bool,
    /// The client dropped the response before the upstream stream ended.
    client_disconnect: bool,
}

impl ToolCallLog {
    pub(super) fn new(context: McpLogContext, expected_id: Option<Value>) -> Self {
        Self {
            context: Some(context),
            expected_id,
            http_code: None,
            result: ToolCallResult::default(),
            observed: false,
            logged: false,
            client_disconnect: false,
        }
    }

    pub(super) fn set_http_code(&mut self, code: i32) {
        self.http_code = Some(code);
    }

    /// Replace the recorded error.
    pub(super) fn set_error(&mut self, error: impl Into<String>) {
        self.result.error = Some(error.into());
    }

    /// Record `error` unless one was already recorded.
    pub(super) fn set_error_if_none(&mut self, error: impl Into<String>) {
        if self.result.error.is_none() {
            self.result.error = Some(error.into());
        }
    }

    pub(super) fn observe(&mut self, value: &Value) {
        self.observed |= self.result.observe(value, self.expected_id.as_ref());
    }

    /// The client dropped the response before the upstream stream ended, so a
    /// missing response is expected rather than an error.
    pub(super) fn mark_client_disconnect(&mut self) {
        self.client_disconnect = true;
    }

    pub(super) fn has_jsonrpc_error(&self) -> bool {
        self.result.jsonrpc_code.is_some()
    }

    pub(super) fn expects_response(&self) -> bool {
        self.expected_id.is_some()
    }

    /// Record a locally rejected tool call.
    pub(super) fn reject(&mut self, code: i32, error: impl Into<String>) {
        self.result.jsonrpc_code = Some(code);
        self.result.error = Some(error.into());
    }

    fn complete(&mut self) {
        if self.logged {
            return;
        }
        self.logged = true;
        if !self.client_disconnect
            && self.expects_response()
            && !self.observed
            && self
                .http_code
                .is_some_and(|code| (200..300).contains(&code))
        {
            self.set_error_if_none("missing JSON-RPC response");
        }
        let Some(context) = self.context.take() else {
            return;
        };
        context.finish(
            self.http_code,
            self.result.jsonrpc_code,
            self.result.tool_is_error,
            self.result.error.take(),
        );
    }
}

impl Drop for ToolCallLog {
    fn drop(&mut self) {
        self.complete();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(value: Value, expected_id: Option<Value>) -> ToolCallResult {
        let mut result = ToolCallResult::default();
        result.observe(&value, expected_id.as_ref());
        result
    }

    #[test]
    fn records_a_matching_response_without_result_or_error() {
        let mut result = ToolCallResult::default();
        let value = serde_json::json!({"jsonrpc": "2.0", "id": 1});
        assert!(result.observe(&value, Some(&serde_json::json!(1))));
        assert_eq!(
            result.error.as_deref(),
            Some("JSON-RPC response has no result or error")
        );
        assert_eq!(result.tool_is_error, None);
    }

    #[test]
    fn observes_jsonrpc_errors() {
        let result = observe(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 7,
                "error": {"code": -32602, "message": "invalid params"},
            }),
            Some(serde_json::json!(7)),
        );
        assert_eq!(result.jsonrpc_code, Some(-32602));
        assert_eq!(result.error.as_deref(), Some("invalid params"));
        assert_eq!(result.tool_is_error, None);
    }

    #[test]
    fn observes_tool_results_and_defaults_is_error_to_false() {
        let result = observe(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": "call-1",
                "result": {"content": []},
            }),
            Some(serde_json::json!("call-1")),
        );
        assert_eq!(result.jsonrpc_code, None);
        assert_eq!(result.tool_is_error, Some(false));
        assert_eq!(result.error, None);

        let result = observe(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": "call-1",
                "result": {"content": [], "isError": true},
            }),
            Some(serde_json::json!("call-1")),
        );
        assert_eq!(result.tool_is_error, Some(true));
    }

    #[test]
    fn ignores_other_ids_and_notifications() {
        let result = observe(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {"isError": true},
            }),
            Some(serde_json::json!(1)),
        );
        assert_eq!(result, ToolCallResult::default());

        let result = observe(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"isError": true},
            }),
            None,
        );
        assert_eq!(result, ToolCallResult::default());
    }
}
