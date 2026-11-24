//! Provider-neutral gateway errors and their provider-specific wire formats.

use std::fmt;

use actix_cloud::{
    actix_web::{HttpRequest, HttpResponse, http::StatusCode, web::Bytes},
    state::GlobalState,
    tracing::warn,
};
use serde::Serialize;

use crate::{
    api::{Request, Sauron},
    core::{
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
    /// The upstream request failed, with a human-readable detail.
    Upstream(String),
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(message) => f.write_str(message),
            Self::ModelNotFound(model) => write!(f, "model not found: {model}"),
            Self::ModelForbidden(model) => write!(f, "model forbidden: {model}"),
            Self::Upstream(message) => write!(f, "upstream error: {message}"),
        }
    }
}

/// Wire format of gateway errors for one provider protocol.
pub(super) trait ErrorProtocol {
    /// HTTP status code of `error`.
    fn status(&self, error: &GatewayError) -> StatusCode;

    /// Render the provider-specific response body in `error`.
    fn body(&self, error: &GatewayError) -> Bytes;

    /// Render `error` in this protocol's response format.
    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse;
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
        GatewayError::Upstream(message) => message.clone(),
    }
}

/// Anthropic error type of `error`.
fn anthropic_kind(error: &GatewayError) -> &'static str {
    match error {
        GatewayError::InvalidRequest(_) => "invalid_request_error",
        GatewayError::ModelNotFound(_) => "not_found_error",
        GatewayError::ModelForbidden(_) => "permission_error",
        GatewayError::Upstream(_) => "api_error",
    }
}

/// Anthropic error protocol.
pub(super) struct AnthropicError;

impl ErrorProtocol for AnthropicError {
    fn status(&self, error: &GatewayError) -> StatusCode {
        match error {
            GatewayError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            GatewayError::ModelNotFound(_) => StatusCode::NOT_FOUND,
            GatewayError::ModelForbidden(_) => StatusCode::FORBIDDEN,
            GatewayError::Upstream(_) => StatusCode::BAD_GATEWAY,
        }
    }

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

    fn response(
        &self,
        error: &GatewayError,
        body: Bytes,
        req: &HttpRequest,
        request: &Request,
    ) -> HttpResponse {
        let mut response = HttpResponse::build(self.status(error));
        if !request.extension.trace_id.is_empty() {
            response.insert_header(("request-id", request.extension.trace_id.as_str()));
        }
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

#[cfg(test)]
mod tests {
    use actix_cloud::actix_web::http::StatusCode;

    use super::{
        AnthropicError, ErrorDetail, ErrorEnvelope, ErrorProtocol, GatewayError, anthropic_message,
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
}
