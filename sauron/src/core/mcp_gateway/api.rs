use std::{collections::BTreeSet, time::Instant};

use actix_cloud::{
    actix_web::{
        HttpRequest, HttpResponse,
        http::{Method, StatusCode, header},
        web::{Bytes, Data, Path, ReqData},
    },
    response::RspResult,
    tracing::warn,
};
use serde_json::{Value, json};

use super::{
    log::{McpLogContext, RequestMeta, ToolCallLog},
    stream::{ContentKind, ResponseStream, StreamMode, content_kind, filter_disabled_tools},
};
use crate::{
    api::{KeepErrorBody, Request, Sauron},
    core::{
        entity::upstream_mcps,
        gateway::{error_chain, response_builder},
        http_client_with,
        upstream_mcp::service::{UpstreamMcpService, UpstreamMcpServiceError, header_map},
    },
};

/// Headers forwarded from the client to the upstream MCP.
const FORWARD_REQUEST_HEADERS: [&str; 5] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

/// `POST`/`GET`/`DELETE /mcp/{name}`: forward Streamable HTTP MCP traffic to
/// the enabled upstream MCP with that name. `tools/call` requests are logged;
/// `GET`/`DELETE` are forwarded without a log.
pub async fn mcp_gateway(
    path: Path<String>,
    req: HttpRequest,
    request: ReqData<Request>,
    sauron: Data<Sauron>,
    body: Bytes,
) -> RspResult<HttpResponse> {
    let mut response = mcp_gateway_inner(path, req, request, sauron, body).await?;
    // Keep upstream error bodies that the app-level error middleware would
    // otherwise drop.
    response.extensions_mut().insert(KeepErrorBody);
    Ok(response)
}

async fn mcp_gateway_inner(
    path: Path<String>,
    req: HttpRequest,
    request: ReqData<Request>,
    sauron: Data<Sauron>,
    body: Bytes,
) -> RspResult<HttpResponse> {
    let name = path.into_inner();
    let started_at = Instant::now();
    let upstream = match UpstreamMcpService::new(&sauron.db.conn)
        .get_by_name(&name)
        .await
    {
        Ok(upstream) if upstream.enable => upstream,
        Ok(_) => return Ok(HttpResponse::NotFound().finish()),
        Err(UpstreamMcpServiceError::NotFound) => return Ok(HttpResponse::NotFound().finish()),
        Err(err) => {
            warn!(name = %name, error = %err, "failed to load upstream MCP");
            return Ok(HttpResponse::InternalServerError().finish());
        }
    };

    if req.method() == Method::POST {
        return forward_post(&upstream, &req, &request, &sauron, &body, started_at).await;
    }
    if req.method() == Method::GET || req.method() == Method::DELETE {
        return forward(
            UpstreamRequest {
                upstream: &upstream,
                req: &req,
                body: &body,
            },
            None,
            None,
        )
        .await;
    }
    Ok(HttpResponse::MethodNotAllowed().finish())
}

/// Borrowed inputs of one forward attempt.
#[derive(Clone, Copy)]
struct UpstreamRequest<'a> {
    upstream: &'a upstream_mcps::Model,
    req: &'a HttpRequest,
    body: &'a Bytes,
}

/// Dispatch one JSON-RPC message: `tools/call` is logged and may be rejected
/// locally, `tools/list` has blacklisted tools filtered out, and everything
/// else is forwarded untouched.
async fn forward_post(
    upstream: &upstream_mcps::Model,
    req: &HttpRequest,
    request: &Request,
    sauron: &Sauron,
    body: &Bytes,
    started_at: Instant,
) -> RspResult<HttpResponse> {
    let request_upstream = UpstreamRequest {
        upstream,
        req,
        body,
    };
    match classify_request(body) {
        RequestKind::ToolCall { name, id } => {
            forward_tool_call(request_upstream, request, sauron, name, id, started_at).await
        }
        RequestKind::ToolList => {
            let disabled = disabled_tools(upstream);
            forward(request_upstream, disabled, None).await
        }
        RequestKind::Other => forward(request_upstream, None, None).await,
    }
}

/// Forward a tool call, rejecting malformed requests and disabled tools
/// locally while logging every call.
async fn forward_tool_call(
    request_upstream: UpstreamRequest<'_>,
    request: &Request,
    sauron: &Sauron,
    tool_name: Option<String>,
    id: Option<Value>,
    started_at: Instant,
) -> RspResult<HttpResponse> {
    let UpstreamRequest { upstream, req, .. } = request_upstream;
    let Some(meta) = request_meta(req, request) else {
        return Ok(HttpResponse::Unauthorized().finish());
    };
    let context = McpLogContext::new(
        sauron.db.conn.clone(),
        upstream,
        meta,
        tool_name.clone().unwrap_or_default(),
        started_at,
    );
    let mut log = ToolCallLog::new(context, id.clone());

    let Some(tool_name) = tool_name else {
        let message = "Invalid params: tools/call requires params.name";
        log.reject(-32602, message);
        return Ok(local_error_response(id.as_ref(), -32602, message));
    };
    if upstream
        .tools
        .0
        .get(&tool_name)
        .is_some_and(|tool| tool.disable)
    {
        log.reject(-32601, format!("tool `{tool_name}` is disabled"));
        return Ok(local_error_response(
            id.as_ref(),
            -32601,
            "Method not found",
        ));
    }
    forward(request_upstream, None, Some(log)).await
}

/// Send the request to the upstream MCP and stream or buffer its response.
async fn forward(
    request: UpstreamRequest<'_>,
    disabled: Option<BTreeSet<String>>,
    log: Option<ToolCallLog>,
) -> RspResult<HttpResponse> {
    let UpstreamRequest {
        upstream,
        req,
        body,
    } = request;
    let mut log = log;
    let client = match http_client_with(upstream.idle_timeout, upstream.timeout) {
        Ok(client) => client,
        Err(err) => {
            let error = error_chain(&err);
            if let Some(log) = &mut log {
                log.set_error(error.clone());
            }
            warn!(upstream = %upstream.name, error = %error, "failed to build MCP HTTP client");
            return Ok(HttpResponse::InternalServerError().finish());
        }
    };
    let headers = match upstream_headers(upstream, req) {
        Ok(headers) => headers,
        Err(error) => {
            if let Some(log) = &mut log {
                log.set_error(error.clone());
            }
            warn!(upstream = %upstream.name, error = %error, "invalid upstream MCP headers");
            return Ok(HttpResponse::InternalServerError().finish());
        }
    };
    let method = if req.method() == Method::POST {
        reqwest::Method::POST
    } else if req.method() == Method::GET {
        reqwest::Method::GET
    } else if req.method() == Method::DELETE {
        reqwest::Method::DELETE
    } else {
        return Ok(HttpResponse::MethodNotAllowed().finish());
    };
    let mut builder = client.request(method, &upstream.url).headers(headers);
    if req.method() == Method::POST && !body.is_empty() {
        builder = builder.body(body.clone());
    }
    let response = match builder.send().await {
        Ok(response) => response,
        Err(err) => {
            let error = error_chain(&err);
            if let Some(log) = &mut log {
                log.set_error(error.clone());
            }
            warn!(upstream = %upstream.name, error = %error, "upstream MCP request failed");
            return Ok(HttpResponse::BadGateway().finish());
        }
    };

    let status =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let status_code = i32::from(status.as_u16());
    if let Some(log) = &mut log {
        log.set_http_code(status_code);
        if !status.is_success() {
            log.set_error_if_none(format!("upstream returned HTTP {status_code}"));
        }
    }

    let kind = content_kind(response.headers());
    let encoded = response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .is_some_and(|value| {
            !value
                .to_str()
                .is_ok_and(|value| value.eq_ignore_ascii_case("identity"))
        });
    let buffer = !encoded
        && (((log.is_some() || disabled.is_some()) && kind == ContentKind::Json)
            || (log.is_some() && !status.is_success()));
    if buffer {
        return Ok(buffer_response(response, status, disabled, log).await);
    }

    let headers = response.headers().clone();
    let transform = !encoded && kind == ContentKind::Sse && (log.is_some() || disabled.is_some());
    let mut builder = response_builder(status, &headers, transform);
    if transform {
        return Ok(builder.streaming(ResponseStream::new(
            response.bytes_stream(),
            StreamMode::Sse { disabled },
            log,
        )));
    }
    if let Some(log) = log {
        return Ok(builder.streaming(ResponseStream::new(
            response.bytes_stream(),
            StreamMode::PassThrough,
            Some(log),
        )));
    }
    Ok(builder.streaming(response.bytes_stream()))
}

/// Buffer a JSON response to filter tools or to log a tool call.
async fn buffer_response(
    response: reqwest::Response,
    status: StatusCode,
    disabled: Option<BTreeSet<String>>,
    mut log: Option<ToolCallLog>,
) -> HttpResponse {
    let headers = response.headers().clone();
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(err) => {
            if let Some(log) = &mut log {
                log.set_error(error_chain(&err));
            }
            return HttpResponse::BadGateway().finish();
        }
    };
    let mut body = bytes.clone();
    let mut rewritten = false;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(mut value) => {
            if let Some(disabled) = &disabled
                && filter_disabled_tools(&mut value, disabled)
            {
                body = Bytes::from(serde_json::to_vec(&value).unwrap_or_else(|_| bytes.to_vec()));
                rewritten = true;
            }
            if let Some(log) = &mut log {
                log.observe(&value);
                if !status.is_success() && !log.has_jsonrpc_error() && !bytes.is_empty() {
                    log.set_error(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        }
        Err(_) => {
            if let Some(log) = &mut log {
                if status.is_success() {
                    if bytes.is_empty() {
                        if log.expects_response() {
                            log.set_error("empty response body");
                        }
                    } else {
                        log.set_error_if_none("invalid JSON response body");
                    }
                } else if !bytes.is_empty() {
                    log.set_error(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        }
    }
    // Dropping `log` writes the tool call log.
    response_builder(status, &headers, rewritten).body(body)
}

/// Build the upstream request headers: configured headers first, then MCP
/// protocol headers from the client overriding them, and defaults for missing
/// ones. Client credentials are never forwarded.
fn upstream_headers(
    upstream: &upstream_mcps::Model,
    req: &HttpRequest,
) -> Result<reqwest::header::HeaderMap, String> {
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in header_map(&upstream.headers).map_err(|err| err.to_string())? {
        headers.insert(name, value);
    }
    for name in FORWARD_REQUEST_HEADERS {
        if let Some(value) = req.headers().get(name) {
            let value = reqwest::header::HeaderValue::from_bytes(value.as_bytes())
                .map_err(|_| format!("invalid header `{name}`"))?;
            headers.insert(reqwest::header::HeaderName::from_static(name), value);
        }
    }
    if req.method() == Method::POST && !headers.contains_key(reqwest::header::CONTENT_TYPE) {
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
    }
    if !headers.contains_key(reqwest::header::ACCEPT) {
        headers.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("application/json, text/event-stream"),
        );
    }
    headers.insert(
        reqwest::header::ACCEPT_ENCODING,
        reqwest::header::HeaderValue::from_static("identity"),
    );
    Ok(headers)
}

/// Request information needed by the tool call log.
fn request_meta(req: &HttpRequest, request: &Request) -> Option<RequestMeta> {
    Some(RequestMeta {
        virtual_key_id: request.token.vkid?,
        virtual_key_name: request.token.vkname.clone().unwrap_or_default(),
        session_id: header_value(req, "mcp-session-id"),
        client_ip: Some(request.extension.real_ip.ip().to_string()),
        user_agent: header_value(req, header::USER_AGENT.as_str()),
    })
}

/// Read a non-empty trimmed header as a string.
fn header_value(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Set of tool names blacklisted by the upstream configuration.
fn disabled_tools(upstream: &upstream_mcps::Model) -> Option<BTreeSet<String>> {
    let disabled: BTreeSet<_> = upstream
        .tools
        .0
        .iter()
        .filter(|(_, tool)| tool.disable)
        .map(|(name, _)| name.clone())
        .collect();
    (!disabled.is_empty()).then_some(disabled)
}

/// JSON-RPC error response for a locally rejected call; notifications accept
/// with an empty `202`.
fn local_error_response(id: Option<&Value>, code: i32, message: &str) -> HttpResponse {
    match id {
        Some(id) => HttpResponse::Ok().json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        })),
        None => HttpResponse::Accepted().finish(),
    }
}

/// Kind of JSON-RPC message carried by a POST body.
#[derive(Debug, PartialEq)]
enum RequestKind {
    ToolCall {
        name: Option<String>,
        id: Option<Value>,
    },
    ToolList,
    Other,
}

fn classify_request(body: &[u8]) -> RequestKind {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return RequestKind::Other;
    };
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return RequestKind::Other;
    };
    match method {
        "tools/call" => RequestKind::ToolCall {
            name: value
                .pointer("/params/name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            id: value.get("id").filter(|id| !id.is_null()).cloned(),
        },
        "tools/list" => RequestKind::ToolList,
        _ => RequestKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_jsonrpc_messages() {
        assert_eq!(
            classify_request(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_file"}}"#
            ),
            RequestKind::ToolCall {
                name: Some("read_file".to_owned()),
                id: Some(json!(1)),
            }
        );
        assert_eq!(
            classify_request(br#"{"jsonrpc":"2.0","id":"x","method":"tools/list"}"#),
            RequestKind::ToolList
        );
        assert_eq!(
            classify_request(br#"{"jsonrpc":"2.0","method":"initialize","id":1}"#),
            RequestKind::Other
        );
        assert_eq!(classify_request(b"not json"), RequestKind::Other);
    }

    #[test]
    fn classifies_malformed_tool_calls() {
        assert_eq!(
            classify_request(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}"#),
            RequestKind::ToolCall {
                name: None,
                id: Some(json!(1)),
            }
        );
        let notification = classify_request(
            br#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"read_file"}}"#,
        );
        assert!(matches!(
            notification,
            RequestKind::ToolCall {
                name: Some(_),
                id: None
            }
        ));
    }

    #[test]
    fn collects_disabled_tool_names() {
        use std::collections::BTreeMap;

        use crate::core::entity::upstream_mcps::{McpTool, McpTools};

        let upstream = upstream_mcps::Model {
            tools: McpTools(BTreeMap::from([
                (
                    "read_file".to_owned(),
                    McpTool {
                        disable: true,
                        ..Default::default()
                    },
                ),
                ("write_file".to_owned(), McpTool::default()),
            ])),
            ..Default::default()
        };
        assert_eq!(
            disabled_tools(&upstream),
            Some(BTreeSet::from(["read_file".to_owned()]))
        );

        let upstream = upstream_mcps::Model::default();
        assert_eq!(disabled_tools(&upstream), None);
    }
}
