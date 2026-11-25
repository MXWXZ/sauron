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
    value.get("error").is_some_and(Value::is_object)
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
        None => {
            ctx.losses.synthesized(
                "/error/type",
                "Responses error had no `type`; `api_error` was synthesized",
                None,
            );
            "api_error".into()
        }
    };
    decode_error_body(error, kind, "Responses", ctx)
}

pub(crate) fn encode(error: &ErrorBody, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    encode_error_body(error, "Responses", ctx)
}
