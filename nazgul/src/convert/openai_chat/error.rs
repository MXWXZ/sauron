use serde_json::{Map, Value};

use crate::{
    Error,
    convert::error_type_to_openai,
    ir::ErrorBody,
    util::{Ctx, as_object, get_string, required_string},
};

pub(crate) fn is_error(value: &Value) -> bool {
    value.get("error").is_some_and(|error| error.is_object())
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
    let body = decode_error_body(error, kind, "Chat Completions", ctx)?;
    ctx.unknown_fields(map, &["error"], "");
    Ok(body)
}

/// Decode the fields shared by the OpenAI error envelopes. Callers parse the
/// envelope and `type` field first because Responses allows a missing type.
pub(crate) fn decode_error_body(
    error: &Map<String, Value>,
    kind: String,
    target: &str,
    ctx: &mut Ctx<'_>,
) -> Result<ErrorBody, Error> {
    let message = required_string(error, "message", "/error", ctx)?;
    let param = get_string(error, "param", "/error", ctx)?;
    let code = get_string(error, "code", "/error", ctx)?;
    if let Some(value) = error.get("misalignment").filter(|value| !value.is_null()) {
        ctx.losses.dropped(
            "/error/misalignment",
            format!("Anthropic error bodies have no {target} misalignment details"),
            Some(value),
        );
    }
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
        ctx.losses.dropped(
            "/request_id",
            format!("Anthropic `request_id` has no {target} error body field"),
            None,
        );
    }
    let kind = error_type_to_openai(&error.kind, "/error/type", ctx);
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
    let mut map = Map::new();
    map.insert("error".into(), Value::Object(inner));
    Ok(Value::Object(map))
}
