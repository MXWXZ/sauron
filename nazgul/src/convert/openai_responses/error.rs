use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::openai_chat::error::{decode_error_body, encode_error_body},
    ir::ErrorBody,
    util::{Ctx, as_object, get_string, get_string_lossy, required_string},
};

/// Whether `value` is a Responses error envelope, a failed response object
/// (a normal response has `error: null`), or a stream `error` event.
pub(crate) fn is_error(value: &Value) -> bool {
    if value.get("type").and_then(Value::as_str) == Some("error") {
        // Anthropic errors use `type: "error"` with an `error` object; a
        // Responses stream error event is flat and carries `message` instead.
        return value.get("error").is_none()
            && value
                .get("message")
                .is_some_and(|message| !message.is_null());
    }
    value.get("error").is_some_and(Value::is_object)
}

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<ErrorBody, Error> {
    let map = as_object(value, "", ctx)?;
    if map.get("type").and_then(Value::as_str) == Some("error") && map.get("error").is_none() {
        return decode_stream_event(map, ctx);
    }
    let error = as_object(
        map.get("error")
            .ok_or_else(|| ctx.invalid("/error", "missing error object"))?,
        "/error",
        ctx,
    )?;
    let declared_type = match get_string(error, "type", "/error", ctx)? {
        Some(kind) if kind.is_empty() => {
            ctx.losses.invalid(
                "/error/type",
                "Responses error `type` is an empty string; it was treated as absent",
                Some(&Value::String(kind)),
            );
            None
        }
        other => other,
    };
    let (kind, type_source_path) = match declared_type {
        Some(kind) => (kind, "/error/type".to_owned()),
        None => match get_string_lossy(error, "code", "/error", ctx)? {
            Some(code) if !code.is_empty() => {
                ctx.losses.approximated(
                    "/error/code",
                    "Responses error had no `type`; its `code` was used as the error type",
                    None,
                );
                (code, "/error/code".to_owned())
            }
            _ => {
                ctx.losses.synthesized(
                    "/error/type",
                    "Responses error had no `type`; `api_error` was synthesized",
                    None,
                );
                ("api_error".into(), "/error/type".to_owned())
            }
        },
    };
    // A failed Response object is detected as an error body; report the
    // discarded response fields (defaults/null/empty values are not losses).
    if map.get("object").and_then(Value::as_str) == Some("response") {
        crate::convert::openai_responses::response::report_failed_response_fields(map, "", ctx);
    } else {
        ctx.unknown_fields(map, &["error", "request_id"], "");
    }
    let mut body = decode_error_body(error, kind, "Responses", ctx)?;
    body.request_id = get_string(map, "request_id", "", ctx)?;
    body.type_source_path = type_source_path;
    Ok(body)
}

/// Decode the flat `error` event emitted by the Responses stream API.
fn decode_stream_event(map: &Map<String, Value>, ctx: &mut Ctx<'_>) -> Result<ErrorBody, Error> {
    let message = required_string(map, "message", "", ctx)?;
    let code = get_string_lossy(map, "code", "", ctx)?;
    let param = get_string(map, "param", "", ctx)?;
    let kind = match code.as_deref().filter(|code| !code.is_empty()) {
        Some(code) => {
            ctx.losses.approximated(
                "/code",
                "Responses error event has no error type; its code was used as the error type",
                Some(&Value::String(code.to_owned())),
            );
            code.to_owned()
        }
        None => {
            ctx.losses.synthesized(
                "/error/type",
                "Responses error event had no `code`; `api_error` was synthesized",
                None,
            );
            "api_error".into()
        }
    };
    if let Some(sequence) = map
        .get("sequence_number")
        .filter(|sequence| !sequence.is_null())
    {
        ctx.losses.dropped(
            "/sequence_number",
            "error event sequence numbers have no target representation",
            Some(sequence),
        );
    }
    let misalignment = map
        .get("misalignment")
        .filter(|value| !value.is_null())
        .cloned();
    let type_source_path = if code.as_deref().is_some_and(|code| !code.is_empty()) {
        "/code"
    } else {
        "/error/type"
    };
    ctx.unknown_fields(
        map,
        &[
            "type",
            "code",
            "message",
            "param",
            "sequence_number",
            "misalignment",
        ],
        "",
    );
    Ok(ErrorBody {
        kind,
        message,
        code,
        param,
        request_id: None,
        type_source_path: type_source_path.into(),
        code_source_path: "/code".into(),
        param_source_path: "/param".into(),
        misalignment_source_path: "/misalignment".into(),
        misalignment,
        dialect: crate::ir::ErrorDialect::OpenAi,
    })
}

pub(crate) fn encode(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    encode_error_body(error, "Responses", ctx)
}

/// Render an error as a Responses stream `error` event payload. The caller owns
/// the event framing and `sequence_number`.
pub(crate) fn encode_stream_event(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Value {
    if error.request_id.is_some() {
        ctx.losses.dropped(
            "/request_id",
            "Responses stream error events have no `request_id` field",
            None,
        );
    }
    if error.misalignment.is_some() {
        let path = if error.misalignment_source_path.is_empty() {
            "/error/misalignment"
        } else {
            &error.misalignment_source_path
        };
        ctx.losses.dropped(
            path,
            "Responses stream error events have no `misalignment` field",
            error.misalignment.as_ref(),
        );
    }
    let type_path = if error.type_source_path.is_empty() {
        "/error/type"
    } else {
        &error.type_source_path
    };
    let kind = if error.dialect == crate::ir::ErrorDialect::Anthropic {
        crate::convert::error_type_to_openai(&error.kind, type_path, ctx)
    } else {
        error.kind.clone()
    };
    let code = match &error.code {
        Some(code) => {
            if code != &kind {
                ctx.losses.dropped(
                    type_path,
                    "Responses stream error events carry a single `code`; the error type was dropped",
                    Some(&Value::String(kind)),
                );
            }
            code.clone()
        }
        None => kind,
    };
    json!({
        "type": "error",
        "code": code,
        "message": error.message,
        "param": error.param.clone().map(Value::String).unwrap_or(Value::Null)
    })
}
