//! Provider-neutral gateway errors and their provider-specific wire formats.

use std::fmt;

use actix_cloud::{
    actix_web::{HttpRequest, HttpResponse, HttpResponseBuilder, http::StatusCode, web::Bytes},
    state::GlobalState,
    tracing::warn,
};
use serde::Serialize;

use crate::{
    api::{Request, Sauron},
    core::{
        entity::upstream_llms::Endpoint,
        gateway::logging::RequestLogContext,
        request_log::{CompletedLog, service::RequestLogService},
    },
};

/// Provider-neutral gateway error.
///
/// Handlers raise these before rendering; [`ErrorProtocol`] implementations
/// map them to the status code, error type and message of a provider's API.
#[derive(Debug)]
pub(super) enum GatewayError {
    /// The request itself is invalid, with a human-readable detail.
    InvalidRequest(String),
    /// The requested model does not exist.
    ModelNotFound(String),
    /// The caller may not use the requested model.
    ModelForbidden(String),
    /// A quota or spending limit rejected the request.
    RateLimited(String),
    /// A gateway dependency is temporarily unavailable.
    Unavailable(String),
    /// The upstream request failed, with a human-readable detail.
    Upstream(String),
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(message) => f.write_str(message),
            Self::ModelNotFound(model) => write!(f, "model not found: {model}"),
            Self::ModelForbidden(model) => write!(f, "model forbidden: {model}"),
            Self::RateLimited(message) => write!(f, "rate limited: {message}"),
            Self::Unavailable(message) => write!(f, "service unavailable: {message}"),
            Self::Upstream(message) => write!(f, "upstream error: {message}"),
        }
    }
}

/// Wire format of gateway errors for one provider protocol.
pub(super) trait ErrorProtocol {
    /// HTTP status code of `error`.
    fn status(&self, error: &GatewayError) -> StatusCode {
        gateway_status(error)
    }

    /// Render the provider-specific response body in `error`.
    fn body(&self, error: &GatewayError) -> Bytes;

    /// Render `error` as an SSE error event in this protocol's stream format.
    fn sse_event(&self, error: &GatewayError) -> Bytes;

    /// Render `error` in this protocol's response format.
    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse;
}

/// HTTP status code shared by the supported protocols.
fn gateway_status(error: &GatewayError) -> StatusCode {
    match error {
        GatewayError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
        GatewayError::ModelNotFound(_) => StatusCode::NOT_FOUND,
        GatewayError::ModelForbidden(_) => StatusCode::FORBIDDEN,
        GatewayError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        GatewayError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        GatewayError::Upstream(_) => StatusCode::BAD_GATEWAY,
    }
}

/// Build an error response with the shared trace-id header.
fn error_response(
    status: StatusCode,
    request: &Request,
    request_id_header: &'static str,
) -> HttpResponseBuilder {
    let mut response = HttpResponse::build(status);
    if !request.extension.trace_id.is_empty() {
        response.insert_header((request_id_header, request.extension.trace_id.as_str()));
    }
    response
}

/// Complete `log` with `error` and render the error response.
pub(super) async fn complete_error(
    protocol: &dyn ErrorProtocol,
    error: GatewayError,
    req: &HttpRequest,
    request: &Request,
    sauron: &Sauron,
    global: &GlobalState,
    log: &RequestLogContext,
) -> HttpResponse {
    let status = protocol.status(&error);
    let output_ms = log.failure_ms();
    let body = protocol.body(&error);
    log.body_response(&body).await;
    let data = CompletedLog {
        status_code: Some(i32::from(status.as_u16())),
        error: Some(error.to_string()),
        output_ms,
        ..Default::default()
    };
    let service = RequestLogService::new(&sauron.db.conn, global.memorydb.clone());
    if let Err(err) = log.mark_completed(&service, data).await {
        warn!(
            id = %log.id(),
            error = %err,
            "failed to complete gateway error request log"
        );
    }
    protocol.response(&error, body, req, request)
}

/// Wrap `body` in an SSE error frame.
fn sse_frame(prefix: &[u8], body: Bytes) -> Bytes {
    let mut event = Vec::with_capacity(prefix.len() + body.len() + 2);
    event.extend_from_slice(prefix);
    event.extend_from_slice(&body);
    event.extend_from_slice(b"\n\n");
    Bytes::from(event)
}

/// Anthropic-style error envelope.
#[derive(Serialize)]
struct ErrorEnvelope {
    r#type: &'static str,
    error: ErrorDetail,
}

/// Body of an [`ErrorEnvelope`].
#[derive(Serialize)]
struct ErrorDetail {
    r#type: &'static str,
    message: String,
}

/// Message of `error` in Anthropic's `field: detail` convention.
fn anthropic_message(error: &GatewayError) -> String {
    match error {
        GatewayError::InvalidRequest(message) => message.clone(),
        GatewayError::ModelNotFound(model) => format!("model: {model}"),
        GatewayError::ModelForbidden(model) => format!("model: {model}: permission denied"),
        GatewayError::RateLimited(message) => message.clone(),
        GatewayError::Unavailable(message) => message.clone(),
        GatewayError::Upstream(message) => message.clone(),
    }
}

/// Anthropic error type of `error`.
fn anthropic_kind(error: &GatewayError) -> &'static str {
    match error {
        GatewayError::InvalidRequest(_) => "invalid_request_error",
        GatewayError::ModelNotFound(_) => "not_found_error",
        GatewayError::ModelForbidden(_) => "permission_error",
        GatewayError::RateLimited(_) => "rate_limit_error",
        GatewayError::Unavailable(_) => "api_error",
        GatewayError::Upstream(_) => "api_error",
    }
}

/// Anthropic error protocol.
pub(super) struct AnthropicError;

impl ErrorProtocol for AnthropicError {
    fn body(&self, error: &GatewayError) -> Bytes {
        let envelope = ErrorEnvelope {
            r#type: "error",
            error: ErrorDetail {
                r#type: anthropic_kind(error),
                message: anthropic_message(error),
            },
        };
        Bytes::from(serde_json::to_vec(&envelope).expect("error envelope serializes"))
    }

    fn sse_event(&self, error: &GatewayError) -> Bytes {
        sse_frame(b"event: error\ndata: ", self.body(error))
    }

    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse {
        let mut response = error_response(self.status(error), request, "request-id");
        if let Some(version) = req
            .headers()
            .get("anthropic-version")
            .and_then(|value| value.to_str().ok())
        {
            response.insert_header(("anthropic-version", version));
        }
        response.content_type("application/json").body(body)
    }
}

/// OpenAI-style error envelope.
#[derive(Serialize)]
struct OpenAiErrorEnvelope {
    error: OpenAiErrorDetail,
}

/// Body of an [`OpenAiErrorEnvelope`].
#[derive(Serialize)]
struct OpenAiErrorDetail {
    message: String,
    r#type: &'static str,
    param: Option<&'static str>,
    code: Option<&'static str>,
}

/// Message of `error` in OpenAI's format.
fn openai_message(error: &GatewayError) -> String {
    match error {
        GatewayError::Upstream(message) | GatewayError::Unavailable(message) => message.clone(),
        other => other.to_string(),
    }
}

/// OpenAI error type and code of `error`.
fn openai_kind(error: &GatewayError) -> (&'static str, Option<&'static str>) {
    match error {
        GatewayError::InvalidRequest(_) => ("invalid_request_error", None),
        GatewayError::ModelNotFound(_) => ("invalid_request_error", Some("model_not_found")),
        GatewayError::ModelForbidden(_) => ("permission_error", None),
        GatewayError::RateLimited(_) => ("rate_limit_error", Some("rate_limit_exceeded")),
        GatewayError::Unavailable(_) => ("api_error", None),
        GatewayError::Upstream(_) => ("api_error", None),
    }
}

/// OpenAI error protocol.
pub(super) struct OpenAiError;

impl ErrorProtocol for OpenAiError {
    fn body(&self, error: &GatewayError) -> Bytes {
        let (r#type, code) = openai_kind(error);
        let envelope = OpenAiErrorEnvelope {
            error: OpenAiErrorDetail {
                message: openai_message(error),
                r#type,
                param: None,
                code,
            },
        };
        Bytes::from(serde_json::to_vec(&envelope).expect("error envelope serializes"))
    }

    fn sse_event(&self, error: &GatewayError) -> Bytes {
        sse_frame(b"data: ", self.body(error))
    }

    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        _req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse {
        error_response(self.status(error), request, "x-request-id")
            .content_type("application/json")
            .body(body)
    }
}

/// OpenAI Responses error protocol: buffered errors use the OpenAI envelope,
/// stream errors use a top-level `type`/`code` event.
pub(super) struct ResponsesError;

impl ErrorProtocol for ResponsesError {
    fn body(&self, error: &GatewayError) -> Bytes {
        OpenAiError.body(error)
    }

    fn sse_event(&self, error: &GatewayError) -> Bytes {
        let event = serde_json::json!({
            "type": "error",
            "code": "server_error",
            "message": openai_message(error),
            "param": null,
        });
        sse_frame(
            b"event: error\ndata: ",
            Bytes::from(serde_json::to_vec(&event).expect("error event serializes")),
        )
    }

    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse {
        OpenAiError.response(error, body, req, request)
    }
}

/// Error envelope used by `endpoint`.
pub(super) fn error_protocol(endpoint: Endpoint) -> &'static dyn ErrorProtocol {
    match endpoint {
        Endpoint::AnthropicMessages | Endpoint::AnthropicCountTokens => &AnthropicError,
        Endpoint::OpenAiChatCompletions => &OpenAiError,
        Endpoint::OpenAiResponses => &ResponsesError,
    }
}

/// Build the SSE error event of `endpoint` for `message`.
pub(super) fn sse_error_event(endpoint: Endpoint, message: &str) -> Bytes {
    error_protocol(endpoint).sse_event(&GatewayError::Upstream(message.to_owned()))
}

#[cfg(test)]
mod tests {
    use actix_cloud::actix_web::http::StatusCode;

    use super::{
        AnthropicError, ErrorDetail, ErrorEnvelope, ErrorProtocol, GatewayError, OpenAiError,
        OpenAiErrorDetail, OpenAiErrorEnvelope, anthropic_message, openai_message,
    };

    #[test]
    fn anthropic_status_maps_errors() {
        let protocol = AnthropicError;
        assert_eq!(
            protocol.status(&GatewayError::InvalidRequest("bad".to_owned())),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            protocol.status(&GatewayError::ModelNotFound("claude-x".to_owned())),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            protocol.status(&GatewayError::ModelForbidden("claude-x".to_owned())),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            protocol.status(&GatewayError::RateLimited("quota".to_owned())),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            protocol.status(&GatewayError::Unavailable(
                "scheduler unavailable".to_owned()
            )),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            protocol.status(&GatewayError::Upstream("timed out".to_owned())),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn error_messages_follow_anthropic_convention() {
        assert_eq!(
            anthropic_message(&GatewayError::InvalidRequest("bad".to_owned())),
            "bad"
        );
        assert_eq!(
            anthropic_message(&GatewayError::ModelNotFound("claude-x".to_owned())),
            "model: claude-x"
        );
        assert_eq!(
            anthropic_message(&GatewayError::ModelForbidden("claude-x".to_owned())),
            "model: claude-x: permission denied"
        );
        assert_eq!(
            anthropic_message(&GatewayError::Upstream("timed out".to_owned())),
            "timed out"
        );
    }

    #[test]
    fn neutral_messages_do_not_carry_provider_conventions() {
        assert_eq!(
            GatewayError::ModelNotFound("claude-x".to_owned()).to_string(),
            "model not found: claude-x"
        );
        assert_eq!(
            GatewayError::ModelForbidden("claude-x".to_owned()).to_string(),
            "model forbidden: claude-x"
        );
        assert_eq!(
            GatewayError::Upstream("timed out".to_owned()).to_string(),
            "upstream error: timed out"
        );
    }

    #[test]
    fn error_envelope_has_anthropic_shape() {
        let value = serde_json::to_value(ErrorEnvelope {
            r#type: "error",
            error: ErrorDetail {
                r#type: "not_found_error",
                message: "model: claude-nonexistent".to_owned(),
            },
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "error",
                "error": {
                    "type": "not_found_error",
                    "message": "model: claude-nonexistent",
                }
            })
        );
    }

    #[test]
    fn openai_status_maps_errors() {
        let protocol = OpenAiError;
        assert_eq!(
            protocol.status(&GatewayError::InvalidRequest("bad".to_owned())),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            protocol.status(&GatewayError::ModelNotFound("gpt-x".to_owned())),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            protocol.status(&GatewayError::ModelForbidden("gpt-x".to_owned())),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            protocol.status(&GatewayError::Unavailable(
                "scheduler unavailable".to_owned()
            )),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            protocol.status(&GatewayError::Upstream("timed out".to_owned())),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn openai_messages_use_provider_conventions() {
        assert_eq!(
            openai_message(&GatewayError::InvalidRequest("bad".to_owned())),
            "bad"
        );
        assert_eq!(
            openai_message(&GatewayError::ModelNotFound("gpt-x".to_owned())),
            "model not found: gpt-x"
        );
        assert_eq!(
            openai_message(&GatewayError::ModelForbidden("gpt-x".to_owned())),
            "model forbidden: gpt-x"
        );
        assert_eq!(
            openai_message(&GatewayError::Upstream("timed out".to_owned())),
            "timed out"
        );
    }

    #[test]
    fn openai_error_envelope_has_provider_shape() {
        let value = serde_json::to_value(OpenAiErrorEnvelope {
            error: OpenAiErrorDetail {
                message: "model not found: gpt-x".to_owned(),
                r#type: "invalid_request_error",
                param: None,
                code: Some("model_not_found"),
            },
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "error": {
                    "message": "model not found: gpt-x",
                    "type": "invalid_request_error",
                    "param": null,
                    "code": "model_not_found",
                }
            })
        );
    }
}
