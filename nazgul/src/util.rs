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

    /// Reports every field of `map` that is not in `known` as dropped. `null`
    /// values carry no information and are treated as absent.
    pub(crate) fn unknown_fields(&mut self, map: &Map<String, Value>, known: &[&str], path: &str) {
        for (key, value) in map {
            if known.contains(&key.as_str()) || value.is_null() {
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

/// Source key of a top-level request field in the source protocol, used for
/// loss paths and fields whose names differ per protocol.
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

/// Parse JSON-encoded function arguments. Invalid or non-object arguments are
/// replaced with an empty object so the call keeps its id/name and stays paired
/// with its result; the replacement is reported at `path`.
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

/// Decode tool arguments into the IR object. OpenAI targets keep invalid or
/// non-object strings representable; Anthropic requires an object and reports
/// the loss.
pub(crate) fn decode_tool_arguments(arguments: &str, path: &str, ctx: &mut Ctx<'_>) -> Value {
    if crate::convert::capabilities::tool_arguments_are_strings(ctx.to) {
        return serde_json::from_str::<Value>(arguments)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| Value::Object(Map::new()));
    }
    parse_tool_arguments(arguments, path, ctx)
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

/// Reads an optional string from a provider-extensible scalar field. Numbers
/// and booleans are stringified so a single nonconforming field cannot abort the
/// whole body conversion. The coercion is reported as an approximation.
pub(crate) fn get_string_lossy(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<String>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(value @ (Value::Number(_) | Value::Bool(_))) => {
            let field_path = join_path(path, key);
            ctx.losses.approximated(
                &field_path,
                format!(
                    "expected string, found {}; the scalar was converted to a string",
                    type_name(value)
                ),
                Some(value),
            );
            Ok(Some(value.to_string()))
        }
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

/// Reads an optional integer from a JSON number, accepting fractional values
/// such as the Responses API's float Unix timestamps. Fractional seconds are
/// truncated and reported as an approximation.
pub(crate) fn get_i64_lossy(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<i64>, Error> {
    let Some(value) = map.get(key).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    if let Some(value) = value.as_i64() {
        return Ok(Some(value));
    }
    let Some(number) = value.as_f64() else {
        return Err(ctx.invalid(
            &join_path(path, key),
            format!("expected number, found {}", type_name(value)),
        ));
    };
    if !number.is_finite() || number < i64::MIN as f64 || number > i64::MAX as f64 {
        return Err(ctx.invalid(
            &join_path(path, key),
            format!("number `{number}` is out of integer range"),
        ));
    }
    let truncated = number.trunc();
    if truncated != number {
        ctx.losses.approximated(
            join_path(path, key),
            "timestamp had fractional seconds; it was truncated to whole seconds",
            Some(value),
        );
    }
    Ok(Some(truncated as i64))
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

/// Read a JSON number without converting it to `f64`, preserving the exact
/// literal when `serde_json` arbitrary precision is enabled.
pub(crate) fn get_number(
    map: &Map<String, Value>,
    key: &str,
    path: &str,
    ctx: &Ctx<'_>,
) -> Result<Option<serde_json::Number>, Error> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => Ok(Some(number.clone())),
        Some(value) => Err(ctx.invalid(
            &join_path(path, key),
            format!("expected number, found {}", type_name(value)),
        )),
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

/// Build a deterministic synthetic tool-call id from the source location so it
/// cannot collide with the fixed ids used by earlier versions (or with ids that
/// only resemble them).
pub(crate) fn synthetic_tool_id(prefix: &str, seed: &str) -> String {
    format!("{prefix}_{:016x}", fnv1a64(seed.as_bytes()))
}

/// Returns a sanitized id when `id` is not a valid Anthropic tool id
/// (`^[a-zA-Z0-9_-]+$`). The deterministic replacement keeps a `tool_use` and
/// its `tool_result` matching.
pub(crate) fn sanitized_anthropic_tool_id(id: &str) -> Option<String> {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    (!valid).then(|| format!("toolu_sanitized_{:016x}", fnv1a64(id.as_bytes())))
}

/// Returns a sanitized function name when `name` is not valid for the OpenAI
/// Responses API (`[A-Za-z0-9_-]`, at most 128 characters).
pub(crate) fn sanitized_openai_responses_function_name(name: &str) -> Option<String> {
    sanitized_function_name(name, 128)
}

/// Returns a sanitized function name when `name` is not valid for OpenAI
/// (`[A-Za-z0-9_-]`, at most 64 characters).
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

/// Sanitize a Responses `call_id` (1-64 characters). The same mapping must be
/// applied to the call and its output; callers should build an id map first.
pub(crate) fn sanitize_openai_responses_call_id(id: &str, path: &str, ctx: &mut Ctx<'_>) -> String {
    if !id.is_empty() && id.chars().count() <= 64 {
        return id.to_owned();
    }
    let hash = fnv1a64(id.as_bytes());
    let mut base: String = id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if base.is_empty() {
        base.push_str("call");
    }
    let sanitized = format!("{base}_{hash:016x}");
    ctx.losses.invalid(
        path,
        "OpenAI Responses call ids must be 1-64 characters; a deterministic sanitized id was synthesized",
        Some(&Value::String(id.to_owned())),
    );
    sanitized
}

/// Whether a Chat/Responses tool argument string is a valid JSON object.
pub(crate) fn valid_tool_arguments(arguments: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(arguments).is_ok_and(|value| value.is_object())
}

/// Source pointer of a tool or tool-call name.
///
/// Chat Completions nests the name under `function`/`custom`, while the other
/// protocols put it directly on the tool/call object.
pub(crate) fn tool_name_source_path(from: Format, path: &str, custom: bool) -> String {
    match from {
        Format::OpenAiChatCompletions => {
            if path.starts_with("/functions/") || path.ends_with("/function_call") {
                // Legacy `functions` and `function_call` entries are flat:
                // `{name, ...}`.
                return join_path(path, "name");
            }
            join_path(
                path,
                if custom {
                    "custom/name"
                } else {
                    "function/name"
                },
            )
        }
        Format::OpenAiResponses | Format::AnthropicMessages => join_path(path, "name"),
    }
}

/// Source pointer of a tool parameter/input schema.
pub(crate) fn tool_parameters_source_path(from: Format, path: &str) -> String {
    match from {
        Format::OpenAiChatCompletions => {
            if path.starts_with("/functions/") {
                // Legacy `functions` entries are flat: `{parameters, ...}`.
                join_path(path, "parameters")
            } else {
                join_path(path, "function/parameters")
            }
        }
        Format::OpenAiResponses => join_path(path, "parameters"),
        Format::AnthropicMessages => join_path(path, "input_schema"),
    }
}

/// Source pointer of tool-call arguments.
pub(crate) fn tool_arguments_source_path(from: Format, path: &str, custom: bool) -> String {
    match from {
        Format::OpenAiChatCompletions => {
            let field = if custom {
                "custom/input"
            } else if path.ends_with("/function_call") {
                // Legacy `function_call` is flat: `{name, arguments}`.
                "arguments"
            } else {
                "function/arguments"
            };
            join_path(path, field)
        }
        Format::OpenAiResponses => join_path(path, if custom { "input" } else { "arguments" }),
        Format::AnthropicMessages => join_path(path, "input"),
    }
}

/// Source pointer of a tool-call id (Responses calls it `call_id`).
pub(crate) fn tool_call_id_source_path(from: Format, path: &str) -> String {
    join_path(path, source_field(from, "id", "id", "call_id"))
}

/// Sanitize a tool or tool-call name for Anthropic Messages.
///
/// Anthropic requires `[a-zA-Z0-9_-]`, at most 128 characters for a tool
/// definition and 200 for a `tool_use` block name.
pub(crate) fn sanitize_anthropic_name(
    name: &str,
    limit: usize,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    sanitize_function_name_for(
        name,
        sanitized_function_name(name, limit),
        limit,
        "Anthropic Messages",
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
            let mut reasons = Vec::new();
            if name.is_empty() {
                reasons.push("tool name is empty".to_owned());
            }
            if name.len() > limit {
                reasons.push(format!(
                    "tool name exceeds the {target} {limit}-character function-name limit"
                ));
            }
            if name
                .chars()
                .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
            {
                reasons.push(format!(
                    "tool name contains characters outside the {target} function-name pattern [A-Za-z0-9_-]"
                ));
            }
            ctx.losses.approximated(
                path,
                format!(
                    "{}; a deterministic sanitized name was synthesized",
                    reasons.join(" and ")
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
