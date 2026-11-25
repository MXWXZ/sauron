use std::collections::HashSet;
use std::fmt::Display;

use serde_json::{Map, Value};

use crate::{ConversionOptions, Direction, Error, Format, loss::LossCollector};
/// Conversion context shared by every parser and renderer.
pub(crate) struct Ctx<'a> {
    pub direction: Direction,
    pub from: Format,
    pub to: Format,
    pub options: &'a ConversionOptions,
    pub losses: LossCollector,
    /// Source tool-call ids whose call was dropped entirely. Tool results that
    /// refer to them must be dropped too, otherwise Anthropic rejects the
    /// request with an orphan `tool_result`.
    pub dropped_tool_ids: HashSet<String>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(
        direction: Direction,
        from: Format,
        to: Format,
        options: &'a ConversionOptions,
    ) -> Self {
        Self {
            direction,
            from,
            to,
            options,
            losses: LossCollector::default(),
            dropped_tool_ids: HashSet::new(),
        }
    }

    pub(crate) fn invalid(&self, path: &str, message: impl Display) -> Error {
        Error::InvalidBody {
            direction: self.direction,
            format: self.from,
            message: format!("{path}: {message}"),
        }
    }

    /// Reports every field of `map` that is not in `known` as dropped.
    pub(crate) fn unknown_fields(&mut self, map: &Map<String, Value>, known: &[&str], path: &str) {
        for (key, value) in map {
            if known.contains(&key.as_str()) {
                continue;
            }
            let target = self.to;
            self.losses.dropped(
                join_key(path, key),
                format!("field `{key}` has no representation in {target}"),
                Some(value),
            );
        }
    }

    /// Like [`unknown_fields`](Self::unknown_fields), but also accepts the
    /// configured custom OpenAI reasoning field.
    pub(crate) fn unknown_fields_with_thinking(
        &mut self,
        map: &Map<String, Value>,
        known: &[&str],
        path: &str,
    ) {
        match &self.options.thinking {
            crate::ThinkingField::Custom(name) => {
                let name = name.clone();
                let mut known = known.to_vec();
                known.push(&name);
                self.unknown_fields(map, &known, path);
            }
            _ => self.unknown_fields(map, known, path),
        }
    }
}

pub(crate) fn join_path(base: &str, key: &str) -> String {
    let mut out = String::with_capacity(base.len() + key.len() + 1);
    out.push_str(base);
    out.push('/');
    out.push_str(key);
    out
}

/// Escape a single JSON Pointer reference token (RFC 6901).
pub(crate) fn escape_json_pointer_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Join an object key to a JSON Pointer, escaping `/` and `~` in the key.
pub(crate) fn join_key(base: &str, key: &str) -> String {
    join_path(base, &escape_json_pointer_segment(key))
}

/// Source key of a top-level request field in the source protocol. Loss paths
/// must point at the source document, so encoders use this to name fields that
/// differ between the protocols (for example `stop`/`stop_sequences`, or the
/// Responses API's nested `text.verbosity`).
pub(crate) fn source_field<'a>(
    from: Format,
    anthropic: &'a str,
    chat: &'a str,
    responses: &'a str,
) -> &'a str {
    match from {
        Format::AnthropicMessages => anthropic,
        Format::OpenAiChatCompletions => chat,
        Format::OpenAiResponses => responses,
    }
}

/// Like [`source_field`], as an absolute JSON pointer.
pub(crate) fn source_path(from: Format, anthropic: &str, chat: &str, responses: &str) -> String {
    format!("/{}", source_field(from, anthropic, chat, responses))
}

pub(crate) fn json_number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

pub(crate) fn as_object<'a>(
    value: &'a Value,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<&'a Map<String, Value>, Error> {
    value
        .as_object()
        .ok_or_else(|| ctx.invalid(path, format!("expected object, found {}", type_name(value))))
}

pub(crate) fn as_array<'a>(
    value: &'a Value,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<&'a Vec<Value>, Error> {
    value
        .as_array()
        .ok_or_else(|| ctx.invalid(path, format!("expected array, found {}", type_name(value))))
}

pub(crate) fn as_str<'a>(value: &'a Value, path: &str, ctx: &Ctx<'_>) -> Result<&'a str, Error> {
    value
        .as_str()
        .ok_or_else(|| ctx.invalid(path, format!("expected string, found {}", type_name(value))))
}

pub(crate) fn as_u64(value: &Value, path: &str, ctx: &Ctx<'_>) -> Result<u64, Error> {
    value.as_u64().ok_or_else(|| {
        ctx.invalid(
            path,
            format!("expected unsigned integer, found {}", type_name(value)),
        )
    })
}

pub(crate) fn as_i64(value: &Value, path: &str, ctx: &Ctx<'_>) -> Result<i64, Error> {
    value.as_i64().ok_or_else(|| {
        ctx.invalid(
            path,
            format!("expected integer, found {}", type_name(value)),
        )
    })
}

pub(crate) fn as_f64(value: &Value, path: &str, ctx: &Ctx<'_>) -> Result<f64, Error> {
    value
        .as_f64()
        .ok_or_else(|| ctx.invalid(path, format!("expected number, found {}", type_name(value))))
}

pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Parse the JSON-encoded arguments of a function tool call. Invalid or
/// non-object arguments are replaced with an empty object so the tool call
/// keeps its id and name (and its `tool_result` stays paired); the replacement
/// is reported at `path`.
pub(crate) fn parse_tool_arguments(arguments: &str, path: &str, ctx: &mut Ctx<'_>) -> Value {
    if arguments.trim().is_empty() {
        ctx.losses.synthesized(
            path,
            "empty tool arguments were replaced with an empty object",
            None,
        );
        return Value::Object(Map::new());
    }
    match serde_json::from_str::<Value>(arguments) {
        Ok(value @ Value::Object(_)) => value,
        Ok(other) => {
            ctx.losses.invalid(
                path,
                format!(
                    "tool arguments must decode to a JSON object, found {}",
                    type_name(&other)
                ),
                Some(&other),
            );
            Value::Object(Map::new())
        }
        Err(error) => {
            ctx.losses.invalid(
                path,
                format!("tool arguments are not valid JSON: {error}"),
                Some(&Value::String(arguments.to_owned())),
            );
            Value::Object(Map::new())
        }
    }
}

/// Reads an optional string. `null` is treated as absent.
pub(crate) fn get_string(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<String>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(other) => Err(ctx.invalid(
            &join_path(path, key),
            format!("expected string, found {}", type_name(other)),
        )),
    }
}

pub(crate) fn get_bool(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<bool>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => Err(ctx.invalid(
            &join_path(path, key),
            format!("expected boolean, found {}", type_name(other)),
        )),
    }
}

pub(crate) fn get_u64(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<u64>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_u64(value, &join_path(path, key), ctx).map(Some),
    }
}

pub(crate) fn get_i64(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<i64>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_i64(value, &join_path(path, key), ctx).map(Some),
    }
}

pub(crate) fn get_f64(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<f64>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_f64(value, &join_path(path, key), ctx).map(Some),
    }
}

pub(crate) fn get_object<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<&'a Map<String, Value>>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_object(value, &join_path(path, key), ctx).map(Some),
    }
}

pub(crate) fn get_array<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<&'a Vec<Value>>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_array(value, &join_path(path, key), ctx).map(Some),
    }
}

pub(crate) fn required_string(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<String, Error> {
    get_string(map, key, path, ctx)?
        .ok_or_else(|| ctx.invalid(&join_path(path, key), "missing required string"))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Returns a sanitized id when `id` is not a valid Anthropic tool id.
///
/// Anthropic `tool_use.id` and `tool_result.tool_use_id` must match
/// `^[a-zA-Z0-9_-]+$`. OpenAI tool call ids are opaque and may contain other
/// characters (for example `call.1` or `a:b.c`). Invalid ids are replaced by a
/// deterministic id derived from the original value so that a `tool_use` and
/// its `tool_result` keep matching.
pub(crate) fn sanitized_anthropic_tool_id(id: &str) -> Option<String> {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    (!valid).then(|| format!("toolu_sanitized_{:016x}", fnv1a64(id.as_bytes())))
}

/// Returns a sanitized function name when `name` is not valid for the OpenAI
/// Responses API.
///
/// Responses `FunctionToolParam.name` allows `[A-Za-z0-9_-]` and at most 128
/// characters (twice the Chat Completions limit).
pub(crate) fn sanitized_openai_responses_function_name(name: &str) -> Option<String> {
    sanitized_function_name(name, 128)
}

/// Returns a sanitized function name when `name` is not valid for OpenAI.
///
/// OpenAI `FunctionObject.name` allows `[A-Za-z0-9_-]` and at most 64
/// characters. Anthropic tool names are longer (128 for definitions, 200 in a
/// `tool_use` block), so long names are shortened with a deterministic hash
/// suffix to keep distinct tools distinct.
pub(crate) fn sanitized_openai_function_name(name: &str) -> Option<String> {
    sanitized_function_name(name, 64)
}

/// Sanitize a function name for the Responses API, reporting the rewrite.
pub(crate) fn sanitize_openai_responses_function_name(
    name: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    sanitize_function_name_for(
        name,
        sanitized_openai_responses_function_name(name),
        128,
        "OpenAI Responses",
        path,
        ctx,
    )
}

/// Sanitize a function name for the Chat Completions API, reporting the
/// rewrite.
pub(crate) fn sanitize_openai_chat_function_name(
    name: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    sanitize_function_name_for(
        name,
        sanitized_openai_function_name(name),
        64,
        "OpenAI Chat Completions",
        path,
        ctx,
    )
}

fn sanitize_function_name_for(
    name: &str,
    sanitized: Option<String>,
    limit: usize,
    target: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    match sanitized {
        Some(sanitized) => {
            ctx.losses.approximated(
                path,
                format!(
                    "tool name exceeds the {target} {limit}-character function-name limit; a deterministic shortened name was synthesized"
                ),
                Some(&Value::String(name.to_owned())),
            );
            sanitized
        }
        None => name.to_owned(),
    }
}

fn sanitized_function_name(name: &str, limit: usize) -> Option<String> {
    let valid = !name.is_empty()
        && name.len() <= limit
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if valid {
        return None;
    }
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let hash = fnv1a64(name.as_bytes());
    let suffix = format!("_{hash:012x}");
    let mut base = sanitized;
    if base.is_empty() {
        base.push_str("tool");
    }
    let limit = limit - suffix.len();
    let base = truncate_utf8(&base, limit);
    Some(format!("{base}{suffix}"))
}

/// Truncates `value` to at most `max_bytes`, respecting UTF-8 boundaries.
pub(crate) fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
