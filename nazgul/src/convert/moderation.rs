//! Conversion of OpenAI moderation result envelopes.
//!
//! Chat Completions reports `{input: ChatCompletionModerationResults|Error,
//! output: ...}` where results are wrapped in a `moderation_results` object.
//! Responses reports the same outer object but each side is a single
//! `moderation_result` (or error) body. The shapes are convertible without
//! losing information except for multiple Chat results, which the Responses
//! schema cannot represent.

use serde_json::{Map, Value, json};

use crate::util::{Ctx, join_path};

/// Convert a moderation object into the Chat Completions shape.
pub(crate) fn to_chat(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Value {
    convert(value, path, ctx, Direction::Chat)
}

/// Convert a moderation object into the Responses shape.
pub(crate) fn to_responses(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Value {
    convert(value, path, ctx, Direction::Responses)
}

#[derive(Clone, Copy)]
enum Direction {
    Chat,
    Responses,
}

fn convert(value: &Value, path: &str, ctx: &mut Ctx<'_>, direction: Direction) -> Value {
    let Some(map) = value.as_object() else {
        ctx.losses
            .invalid(path, "moderation must be an object", Some(value));
        return value.clone();
    };
    ctx.unknown_fields(map, &["input", "output"], path);
    let mut output = Map::new();
    for side in ["input", "output"] {
        let converted = match map.get(side) {
            Some(side_value) => {
                let side_path = join_path(path, side);
                match direction {
                    Direction::Chat => side_to_chat(side_value, &side_path, ctx),
                    Direction::Responses => side_to_responses(side_value, &side_path, ctx),
                }
            }
            None => {
                ctx.losses.invalid(
                    path,
                    format!("moderation object is missing the `{side}` side"),
                    None,
                );
                error_body(&format!("moderation `{side}` side is missing"))
            }
        };
        output.insert(side.into(), converted);
    }
    Value::Object(output)
}

fn side_to_chat(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let Some(map) = value.as_object() else {
        ctx.losses
            .invalid(path, "moderation side must be an object", Some(value));
        return error_body("moderation side is not an object");
    };
    match map.get("type").and_then(Value::as_str) {
        Some("moderation_result") => {
            let model = match map.get("model").and_then(Value::as_str) {
                Some(model) => model.to_owned(),
                None => {
                    ctx.losses.synthesized(
                        join_path(path, "model"),
                        "moderation result has no model; an empty model was synthesized",
                        None,
                    );
                    String::new()
                }
            };
            json!({
                "type": "moderation_results",
                "model": model,
                "results": [value.clone()]
            })
        }
        Some("moderation_results") => {
            ctx.unknown_fields(map, &["type", "model", "results"], path);
            value.clone()
        }
        Some("error") => value.clone(),
        other => {
            ctx.losses.invalid(
                path,
                format!(
                    "unknown moderation side type `{}`",
                    other.unwrap_or("<missing>")
                ),
                Some(value),
            );
            error_body("unknown moderation side type")
        }
    }
}

fn side_to_responses(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let Some(map) = value.as_object() else {
        ctx.losses
            .invalid(path, "moderation side must be an object", Some(value));
        return error_body("moderation side is not an object");
    };
    match map.get("type").and_then(Value::as_str) {
        Some("moderation_results") => {
            ctx.unknown_fields(map, &["type", "model", "results"], path);
            let wrapper_model = map.get("model").and_then(Value::as_str).map(str::to_owned);
            let Some(results) = map.get("results").and_then(Value::as_array) else {
                ctx.losses.invalid(
                    path,
                    "moderation results side is missing `results`",
                    Some(value),
                );
                return error_body("moderation results are missing");
            };
            if results.is_empty() {
                ctx.losses.invalid(
                    path,
                    "moderation results array is empty; an error body was synthesized",
                    None,
                );
                return error_body("moderation results are empty");
            }
            for (index, extra) in results.iter().enumerate().skip(1) {
                ctx.losses.dropped(
                    join_path(&join_path(path, "results"), &index.to_string()),
                    "Responses moderation represents one result per side; additional results were dropped",
                    Some(extra),
                );
            }
            let Some(result) = results[0].as_object() else {
                ctx.losses.invalid(
                    join_path(&join_path(path, "results"), "0"),
                    "moderation result must be an object",
                    Some(&results[0]),
                );
                return error_body("moderation result is not an object");
            };
            let mut result = result.clone();
            let result_model = result
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned);
            match (&wrapper_model, &result_model) {
                (Some(wrapper), Some(result_model)) if wrapper != result_model => {
                    ctx.losses.approximated(
                        join_path(path, "model"),
                        "moderation wrapper model differs from the result model; the result model was kept",
                        None,
                    );
                }
                (Some(wrapper), None) => {
                    result.insert("model".into(), Value::String(wrapper.clone()));
                }
                (None, None) => {
                    ctx.losses.synthesized(
                        join_path(path, "model"),
                        "moderation has no model; an empty model was synthesized",
                        None,
                    );
                    result.insert("model".into(), Value::String(String::new()));
                }
                _ => {}
            }
            if !result.contains_key("type") {
                result.insert("type".into(), Value::String("moderation_result".into()));
            }
            Value::Object(result)
        }
        Some("moderation_result") => {
            if !map.contains_key("model") {
                ctx.losses.synthesized(
                    join_path(path, "model"),
                    "moderation result has no model; an empty model was synthesized",
                    None,
                );
            }
            value.clone()
        }
        Some("error") => value.clone(),
        other => {
            ctx.losses.invalid(
                path,
                format!(
                    "unknown moderation side type `{}`",
                    other.unwrap_or("<missing>")
                ),
                Some(value),
            );
            error_body("unknown moderation side type")
        }
    }
}

fn error_body(message: &str) -> Value {
    json!({
        "type": "error",
        "code": "moderation_invalid",
        "message": message
    })
}
