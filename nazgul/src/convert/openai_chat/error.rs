use serde_json::{Map, Value};

use crate::{
    Error,
    convert::error_type_to_openai,
    ir::ErrorBody,
    util::{Ctx, as_object, get_string, get_string_lossy, required_string},
};

pub(crate) fn is_error(value: &Value) -> bool {
    // Anthropic envelopes have a top-level `type: "error"`; do not mistake them
    // for OpenAI errors so the target-dialect fallback can handle them.
    value.get("type").and_then(Value::as_str) != Some("error")
        && value.get("error").is_some_and(|error| error.is_object())
}

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<ErrorBody, Error> {
    let map = as_object(value, "", ctx)?;
    let error = as_object(
        map.get("error")
            .ok_or_else(|| ctx.invalid("/error", "missing error object"))?,
        "/error",
        ctx,
    )?;
    let kind = required_string(error, "type", "/error", ctx)?;
    let mut body = decode_error_body(error, kind, "Chat Completions", ctx)?;
    body.request_id = get_string(map, "request_id", "", ctx)?;
    ctx.unknown_fields(map, &["error", "request_id"], "");
    Ok(body)
}

/// Decode the fields shared by the OpenAI error envelopes. Callers parse the
/// envelope and `type` field first because Responses allows a missing type.
pub(crate) fn decode_error_body(
    error: &Map<String, Value>,
    kind: String,
    _target: &str,
    ctx: &mut Ctx<'_>,
) -> Result<ErrorBody, Error> {
    let message = required_string(error, "message", "/error", ctx)?;
    let param = get_string(error, "param", "/error", ctx)?;
    let code = get_string_lossy(error, "code", "/error", ctx)?;
    let misalignment = error
        .get("misalignment")
        .filter(|value| !value.is_null())
        .cloned();
    ctx.unknown_fields(
        error,
        &["type", "message", "param", "code", "misalignment"],
        "/error",
    );
    Ok(ErrorBody {
        kind,
        message,
        code,
        param,
        request_id: None,
        type_source_path: "/error/type".into(),
        code_source_path: "/error/code".into(),
        param_source_path: "/error/param".into(),
        misalignment_source_path: "/error/misalignment".into(),
        misalignment,
        dialect: crate::ir::ErrorDialect::OpenAi,
    })
}

pub(crate) fn encode(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    encode_error_body(error, "OpenAI", ctx)
}

/// Encode the OpenAI error envelope shared by Chat Completions and Responses.
pub(crate) fn encode_error_body(
    error: &ErrorBody,
    target: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Value, Error> {
    if error.request_id.is_some() {
        let description = if error.dialect == crate::ir::ErrorDialect::OpenAi {
            format!("{target} error bodies have no top-level `request_id` field")
        } else {
            format!("Anthropic `request_id` has no {target} error body field")
        };
        ctx.losses.dropped("/request_id", description, None);
    }
    let kind = if error.dialect == crate::ir::ErrorDialect::Anthropic {
        let path = if error.type_source_path.is_empty() {
            "/error/type"
        } else {
            &error.type_source_path
        };
        error_type_to_openai(&error.kind, path, ctx)
    } else {
        // Chat Completions and Responses share the OpenAI error type space;
        // preserving the type avoids gratuitous approximation.
        error.kind.clone()
    };
    let mut inner = Map::new();
    inner.insert("type".into(), Value::String(kind));
    inner.insert("message".into(), Value::String(error.message.clone()));
    inner.insert(
        "param".into(),
        error
            .param
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    inner.insert(
        "code".into(),
        error.code.clone().map(Value::String).unwrap_or(Value::Null),
    );
    if let Some(misalignment) = &error.misalignment {
        inner.insert("misalignment".into(), misalignment.clone());
    }
    let mut map = Map::new();
    map.insert("error".into(), Value::Object(inner));
    Ok(Value::Object(map))
}
