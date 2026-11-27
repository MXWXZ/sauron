use serde_json::{Map, Value};

use crate::{
    Error,
    convert::error_type_to_anthropic,
    ir::ErrorBody,
    util::{Ctx, as_object, get_string, required_string},
};

pub(crate) fn is_error(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("error")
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
    let message = required_string(error, "message", "/error", ctx)?;
    let request_id = get_string(map, "request_id", "", ctx)?;
    ctx.unknown_fields(error, &["type", "message"], "/error");
    ctx.unknown_fields(map, &["type", "error", "request_id"], "");
    Ok(ErrorBody {
        kind,
        message,
        code: None,
        param: None,
        request_id,
        type_source_path: "/error/type".into(),
        code_source_path: String::new(),
        param_source_path: String::new(),
        misalignment_source_path: String::new(),
        misalignment: None,
        dialect: crate::ir::ErrorDialect::Anthropic,
    })
}

pub(crate) fn encode(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let code_path = if error.code_source_path.is_empty() {
        "/error/code"
    } else {
        &error.code_source_path
    };
    let param_path = if error.param_source_path.is_empty() {
        "/error/param"
    } else {
        &error.param_source_path
    };
    let misalignment_path = if error.misalignment_source_path.is_empty() {
        "/error/misalignment"
    } else {
        &error.misalignment_source_path
    };
    if error.code.is_some() {
        ctx.losses.dropped(
            code_path,
            "Anthropic error bodies have no `code` field",
            None,
        );
    }
    if error.param.is_some() {
        ctx.losses.dropped(
            param_path,
            "Anthropic error bodies have no `param` field",
            None,
        );
    }
    if error.misalignment.is_some() {
        ctx.losses.dropped(
            misalignment_path,
            "Anthropic error bodies have no `misalignment` details",
            None,
        );
    }
    let kind = if error.dialect == crate::ir::ErrorDialect::Anthropic {
        crate::convert::anthropic_error_type_passthrough(&error.kind, "/error/type", ctx)
    } else {
        let path = if error.type_source_path.is_empty() {
            "/error/type"
        } else {
            &error.type_source_path
        };
        error_type_to_anthropic(&error.kind, path, ctx)
    };
    let mut inner = Map::new();
    inner.insert("type".into(), Value::String(kind));
    inner.insert("message".into(), Value::String(error.message.clone()));
    let mut map = Map::new();
    map.insert("type".into(), Value::String("error".into()));
    map.insert("error".into(), Value::Object(inner));
    if let Some(request_id) = &error.request_id {
        map.insert("request_id".into(), Value::String(request_id.clone()));
    }
    Ok(Value::Object(map))
}
