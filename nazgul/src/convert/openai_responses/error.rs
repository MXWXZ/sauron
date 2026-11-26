use serde_json::Value;

use crate::{
    Error,
    convert::openai_chat::error::{decode_error_body, encode_error_body},
    ir::ErrorBody,
    util::{Ctx, as_object, get_string},
};

/// Whether `value` is a Responses API error envelope or a failed response
/// object. A normal response has `error: null`, so it is not misdetected.
pub(crate) fn is_error(value: &Value) -> bool {
    // Anthropic envelopes have a top-level `type: "error"`; do not mistake them
    // for OpenAI errors so the target-dialect fallback can handle them.
    value.get("type").and_then(Value::as_str) != Some("error")
        && value.get("error").is_some_and(Value::is_object)
}

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<ErrorBody, Error> {
    let map = as_object(value, "", ctx)?;
    let error = as_object(
        map.get("error")
            .ok_or_else(|| ctx.invalid("/error", "missing error object"))?,
        "/error",
        ctx,
    )?;
    let kind = match get_string(error, "type", "/error", ctx)? {
        Some(kind) => kind,
        None => match get_string(error, "code", "/error", ctx)? {
            Some(code) if !code.is_empty() => {
                ctx.losses.approximated(
                    "/error/code",
                    "Responses error had no `type`; its `code` was used as the error type",
                    None,
                );
                code
            }
            _ => {
                ctx.losses.synthesized(
                    "/error/type",
                    "Responses error had no `type`; `api_error` was synthesized",
                    None,
                );
                "api_error".into()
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
    Ok(body)
}

pub(crate) fn encode(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    encode_error_body(error, "Responses", ctx)
}
