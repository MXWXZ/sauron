//! Shared helpers for the independent SDK-oracle / property audit.
//!
//! These helpers intentionally re-implement the structural requirements that the
//! official `openai` and `anthropic` Python SDK models enforce, so that the audit
//! tests can check generated payloads without depending on Python at test time.

#![allow(dead_code)]

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use nazgul::{
    ConversionOptions, ConversionOutput, Direction, Error, Format, Loss, LossKind, StreamConverter,
};
use serde_json::{Map, Value};

use crate::support::{has_loss, json_body};

pub use crate::support::Rng;

pub const O: Format = Format::OpenAiChatCompletions;
pub const A: Format = Format::AnthropicMessages;
pub const IN: Direction = Direction::Input;
pub const OUT: Direction = Direction::Output;

pub fn json(value: &Value) -> String {
    serde_json::to_string(value).expect("serializable test value")
}

pub fn conv(dir: Direction, from: Format, to: Format, body: &str) -> ConversionOutput {
    nazgul::convert(dir, from, to, body)
        .unwrap_or_else(|error| panic!("conversion {dir:?} {from:?}->{to:?} failed: {error}"))
}

pub fn conv_json(dir: Direction, from: Format, to: Format, value: &Value) -> ConversionOutput {
    conv(dir, from, to, &json(value))
}

pub fn conv_opts(
    dir: Direction,
    from: Format,
    to: Format,
    body: &str,
    options: &ConversionOptions,
) -> Result<ConversionOutput, Error> {
    nazgul::convert_with_options(dir, from, to, body, options)
}

pub fn parse_out(output: &ConversionOutput) -> Value {
    json_body(output)
}

pub fn assert_has_loss(losses: &[Loss], path: &str, kind: LossKind, label: &str) {
    assert!(
        has_loss(losses, path, kind),
        "{label}: expected a {kind:?} loss at {path}, got:\n{losses:#?}"
    );
}

pub fn loss_set(losses: &[Loss]) -> HashSet<(String, LossKind, String)> {
    losses
        .iter()
        .map(|loss| (loss.path.clone(), loss.kind, loss.description.clone()))
        .collect()
}

/// Resolve a JSON-Pointer-like path (the same shape `Loss::path` uses) in `doc`.
pub fn pointer_resolves(doc: &Value, path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut current = doc;
    for raw in rest.split('/') {
        let token = raw.replace("~1", "/").replace("~0", "~");
        match current {
            Value::Object(map) => match map.get(&token) {
                Some(value) => current = value,
                None => return false,
            },
            Value::Array(items) => {
                let Ok(index) = token.parse::<usize>() else {
                    return false;
                };
                match items.get(index) {
                    Some(value) => current = value,
                    None => return false,
                }
            }
            _ => return false,
        }
    }
    true
}

/// Every non-synthesized loss must point at a value that exists in the source.
pub fn assert_paths_resolve(losses: &[Loss], source: &Value, label: &str) {
    let bad: Vec<_> = losses
        .iter()
        .filter(|loss| loss.kind != LossKind::Synthesized)
        .filter(|loss| !pointer_resolves(source, &loss.path))
        .map(|loss| (loss.path.clone(), loss.kind, loss.description.clone()))
        .collect();
    assert!(
        bad.is_empty(),
        "{label}: loss paths must resolve in the source document, bad paths:\n{bad:#?}\nsource:\n{}",
        serde_json::to_string_pretty(source).unwrap_or_default()
    );
}

pub fn assert_loss_bounds(losses: &[Loss], label: &str) {
    let mut seen = HashSet::new();
    for loss in losses {
        assert!(
            loss.path.starts_with('/'),
            "{label}: loss path must be an absolute JSON pointer: {loss:?}"
        );
        assert!(
            !loss.description.is_empty(),
            "{label}: empty loss description"
        );
        assert!(
            seen.insert((loss.path.clone(), loss.kind, loss.description.clone())),
            "{label}: duplicate loss {loss:?}"
        );
        if let Some(value) = &loss.value {
            let encoded = serde_json::to_vec(value).expect("serializable loss value");
            assert!(
                encoded.len() <= 1024,
                "{label}: loss value exceeds 1024 serialized bytes ({}): {loss:?}",
                encoded.len()
            );
            match value {
                Value::String(text) => assert!(
                    text.len() <= 256,
                    "{label}: loss string value exceeds 256 bytes: {loss:?}"
                ),
                Value::Array(items) => assert!(
                    items.len() <= 16,
                    "{label}: loss array value exceeds 16 items: {loss:?}"
                ),
                Value::Object(map) => assert!(
                    map.len() <= 16,
                    "{label}: loss object value exceeds 16 keys: {loss:?}"
                ),
                _ => {}
            }
        }
    }
}

/// Minimal SSE frame parser used to inspect converted streams.
pub fn parse_sse(text: &str) -> Vec<(Option<String>, String)> {
    let mut events = Vec::new();
    let mut event: Option<String> = None;
    let mut data: Vec<String> = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            if !data.is_empty() {
                events.push((event.take(), data.join("\n")));
                data.clear();
            }
            event = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            event = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
        }
    }
    if !data.is_empty() {
        events.push((event, data.join("\n")));
    }
    events
}

pub fn convert_stream_parts(
    from: Format,
    to: Format,
    parts: &[&[u8]],
    options: &ConversionOptions,
) -> Result<(String, Vec<Loss>), Error> {
    let mut converter = StreamConverter::new(OUT, from, to, options.clone())?;
    let mut output = String::new();
    for part in parts {
        output.push_str(&converter.push(part)?);
    }
    output.push_str(&converter.finish()?);
    Ok((output, converter.take_losses()))
}

pub fn convert_stream(
    from: Format,
    to: Format,
    input: &str,
    chunk_size: usize,
    options: &ConversionOptions,
) -> Result<(String, Vec<Loss>), Error> {
    assert!(chunk_size > 0);
    let mut converter = StreamConverter::new(OUT, from, to, options.clone())?;
    let mut output = String::new();
    for part in input.as_bytes().chunks(chunk_size) {
        output.push_str(&converter.push(part)?);
    }
    output.push_str(&converter.finish()?);
    Ok((output, converter.take_losses()))
}

// ------------------------------------------------------------------ RNG

// ------------------------------------------------------- shape validation

const OPENAI_ROLES: &[&str] = &[
    "system",
    "developer",
    "user",
    "assistant",
    "tool",
    "function",
];
const OPENAI_FINISH: &[&str] = &[
    "stop",
    "length",
    "tool_calls",
    "content_filter",
    "function_call",
];
const OPENAI_SERVICE_TIERS: &[&str] = &["auto", "default", "flex", "scale", "priority", "fast"];
const ANTHROPIC_ROLES: &[&str] = &["user", "assistant", "system"];
const ANTHROPIC_STOP_REASONS: &[&str] = &[
    "end_turn",
    "max_tokens",
    "stop_sequence",
    "tool_use",
    "pause_turn",
    "refusal",
    "model_context_window_exceeded",
];
// The SDK `ErrorResponse.error` discriminated union only accepts these tags.
const ANTHROPIC_ERROR_TYPES: &[&str] = &[
    "invalid_request_error",
    "authentication_error",
    "billing_error",
    "permission_error",
    "not_found_error",
    "rate_limit_error",
    "timeout_error",
    "api_error",
    "overloaded_error",
];
const ANTHROPIC_STREAM_TYPES: &[&str] = &[
    "message_start",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "message_delta",
    "message_stop",
    "ping",
    "error",
];
const ANTHROPIC_BLOCK_TYPES: &[&str] = &[
    "text",
    "thinking",
    "redacted_thinking",
    "tool_use",
    "tool_result",
    "server_tool_use",
    "web_search_tool_result",
    "web_fetch_tool_result",
    "code_execution_tool_result",
    "bash_code_execution_tool_result",
    "text_editor_code_execution_tool_result",
    "tool_search_tool_result",
    "container_upload",
    "image",
    "document",
];

fn is_openai_error(value: &Value) -> bool {
    value.get("error").is_some_and(Value::is_object)
}

fn is_anthropic_error(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("error")
        && value.get("error").is_some_and(Value::is_object)
}

fn check_object<'a>(value: &'a Value, label: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{label}: expected object, found {value}"))
}

fn check_string(value: &Value, label: &str) -> Result<(), String> {
    value
        .is_string()
        .then_some(())
        .ok_or_else(|| format!("{label}: expected string, found {value}"))
}

fn check_number(value: &Value, label: &str) -> Result<(), String> {
    value
        .is_number()
        .then_some(())
        .ok_or_else(|| format!("{label}: expected number, found {value}"))
}

fn check_literal(value: &Value, allowed: &[&str], label: &str) -> Result<(), String> {
    match value.as_str() {
        Some(text) if allowed.contains(&text) => Ok(()),
        _ => Err(format!(
            "{label}: expected one of {allowed:?}, found {value}"
        )),
    }
}

pub fn check_error_shape(format: Format, value: &Value) -> Result<(), String> {
    let map = check_object(value, "error")?;
    let inner = check_object(&map["error"], "error.error")?;
    check_string(&inner["message"], "error.error.message")?;
    match format {
        O => check_string(&inner["type"], "error.error.type")?,
        A => {
            check_literal(&inner["type"], ANTHROPIC_ERROR_TYPES, "error.error.type")?;
            if let Some(request_id) = map.get("request_id") {
                if !request_id.is_null() {
                    check_string(request_id, "error.request_id")?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn check_request_shape(format: Format, value: &Value) -> Result<(), String> {
    match format {
        O => check_openai_request(value),
        A => check_anthropic_request(value),
        _ => Ok(()),
    }
}

fn check_openai_request(value: &Value) -> Result<(), String> {
    let map = check_object(value, "request")?;
    check_string(&map["model"], "request.model")?;
    let messages = map["messages"]
        .as_array()
        .ok_or_else(|| "request.messages: expected array".to_string())?;
    if messages.is_empty() {
        return Err("request.messages: must not be empty".into());
    }
    for (index, message) in messages.iter().enumerate() {
        let label = format!("request.messages[{index}]");
        let message = check_object(message, &label)?;
        let role = message["role"]
            .as_str()
            .ok_or_else(|| format!("{label}.role: expected string"))?;
        if !OPENAI_ROLES.contains(&role) {
            return Err(format!("{label}.role: unknown role {role:?}"));
        }
        match role {
            "system" | "developer" | "user" | "tool" | "function" => {
                if !message.contains_key("content") {
                    return Err(format!("{label}.content: required for {role}"));
                }
                if role == "tool" {
                    check_string(&message["tool_call_id"], &format!("{label}.tool_call_id"))?;
                }
                if role == "function" {
                    check_string(&message["name"], &format!("{label}.name"))?;
                }
                if let Some(parts) = message["content"].as_array() {
                    for (part_index, part) in parts.iter().enumerate() {
                        let part_label = format!("{label}.content[{part_index}]");
                        let part = check_object(part, &part_label)?;
                        let kind = part["type"]
                            .as_str()
                            .ok_or_else(|| format!("{part_label}.type: expected string"))?;
                        let allowed: &[&str] = if role == "user" {
                            &["text", "image_url", "input_audio", "file"]
                        } else {
                            &["text"]
                        };
                        if !allowed.contains(&kind) {
                            return Err(format!("{part_label}.type: {kind:?} invalid for {role}"));
                        }
                        match kind {
                            "text" => check_string(&part["text"], &format!("{part_label}.text"))?,
                            "image_url" => {
                                let image = check_object(
                                    &part["image_url"],
                                    &format!("{part_label}.image_url"),
                                )?;
                                check_string(
                                    &image["url"],
                                    &format!("{part_label}.image_url.url"),
                                )?;
                            }
                            "input_audio" => {
                                let audio = check_object(
                                    &part["input_audio"],
                                    &format!("{part_label}.input_audio"),
                                )?;
                                check_string(
                                    &audio["data"],
                                    &format!("{part_label}.input_audio.data"),
                                )?;
                                check_literal(
                                    &audio["format"],
                                    &["wav", "mp3"],
                                    &format!("{part_label}.input_audio.format"),
                                )?;
                            }
                            "file" => {
                                let file =
                                    check_object(&part["file"], &format!("{part_label}.file"))?;
                                if !file.contains_key("file_data") && !file.contains_key("file_id")
                                {
                                    return Err(format!(
                                        "{part_label}.file: needs file_data or file_id"
                                    ));
                                }
                            }
                            _ => {}
                        }
                    }
                } else if !(message["content"].is_string()
                    || (role == "function" && message["content"].is_null()))
                {
                    return Err(format!("{label}.content: expected string or parts array"));
                }
            }
            "assistant" => {
                if let Some(content) = message.get("content") {
                    if let Some(parts) = content.as_array() {
                        for (part_index, part) in parts.iter().enumerate() {
                            let part_label = format!("{label}.content[{part_index}]");
                            let part = check_object(part, &part_label)?;
                            let kind = part["type"]
                                .as_str()
                                .ok_or_else(|| format!("{part_label}.type: expected string"))?;
                            match kind {
                                "text" => {
                                    check_string(&part["text"], &format!("{part_label}.text"))?
                                }
                                "refusal" => check_string(
                                    &part["refusal"],
                                    &format!("{part_label}.refusal"),
                                )?,
                                other => {
                                    return Err(format!(
                                        "{part_label}.type: unknown assistant part {other:?}"
                                    ));
                                }
                            }
                        }
                    } else if !(content.is_string() || content.is_null()) {
                        return Err(format!("{label}.content: invalid type"));
                    }
                }
                if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for (call_index, call) in calls.iter().enumerate() {
                        let call_label = format!("{label}.tool_calls[{call_index}]");
                        let call = check_object(call, &call_label)?;
                        check_string(&call["id"], &format!("{call_label}.id"))?;
                        match call["type"].as_str() {
                            Some("function") => {
                                let function = check_object(
                                    &call["function"],
                                    &format!("{call_label}.function"),
                                )?;
                                check_string(
                                    &function["name"],
                                    &format!("{call_label}.function.name"),
                                )?;
                                check_string(
                                    &function["arguments"],
                                    &format!("{call_label}.function.arguments"),
                                )?;
                            }
                            Some("custom") => {
                                let custom =
                                    check_object(&call["custom"], &format!("{call_label}.custom"))?;
                                check_string(
                                    &custom["name"],
                                    &format!("{call_label}.custom.name"),
                                )?;
                                check_string(
                                    &custom["input"],
                                    &format!("{call_label}.custom.input"),
                                )?;
                            }
                            other => return Err(format!("{call_label}.type: invalid {other:?}")),
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(tools) = map.get("tools") {
        let tools = tools
            .as_array()
            .ok_or_else(|| "request.tools: expected array".to_string())?;
        for (index, tool) in tools.iter().enumerate() {
            let label = format!("request.tools[{index}]");
            let tool = check_object(tool, &label)?;
            match tool["type"].as_str() {
                Some("function") => {
                    let function = check_object(&tool["function"], &format!("{label}.function"))?;
                    check_string(&function["name"], &format!("{label}.function.name"))?;
                }
                Some("custom") => {
                    let custom = check_object(&tool["custom"], &format!("{label}.custom"))?;
                    check_string(&custom["name"], &format!("{label}.custom.name"))?;
                }
                other => return Err(format!("{label}.type: invalid {other:?}")),
            }
        }
    }
    Ok(())
}

fn check_anthropic_request(value: &Value) -> Result<(), String> {
    let map = check_object(value, "request")?;
    check_string(&map["model"], "request.model")?;
    check_number(&map["max_tokens"], "request.max_tokens")?;
    let messages = map["messages"]
        .as_array()
        .ok_or_else(|| "request.messages: expected array".to_string())?;
    if messages.is_empty() {
        return Err("request.messages: must not be empty".into());
    }
    for (index, message) in messages.iter().enumerate() {
        let label = format!("request.messages[{index}]");
        let message = check_object(message, &label)?;
        let role = message["role"]
            .as_str()
            .ok_or_else(|| format!("{label}.role: expected string"))?;
        if !ANTHROPIC_ROLES.contains(&role) {
            return Err(format!("{label}.role: unknown role {role:?}"));
        }
        if !message.contains_key("content") {
            return Err(format!("{label}.content: required"));
        }
        if let Some(blocks) = message["content"].as_array() {
            for (block_index, block) in blocks.iter().enumerate() {
                check_anthropic_block(
                    block,
                    &format!("{label}.content[{block_index}]"),
                    role == "system",
                )?;
            }
        } else if !message["content"].is_string() {
            return Err(format!("{label}.content: expected string or block array"));
        }
    }
    if let Some(system) = map.get("system") {
        if let Some(blocks) = system.as_array() {
            for (index, block) in blocks.iter().enumerate() {
                check_anthropic_block(block, &format!("request.system[{index}]"), true)?;
            }
        } else if !system.is_string() {
            return Err("request.system: expected string or text block array".into());
        }
    }
    if let Some(tools) = map.get("tools") {
        let tools = tools
            .as_array()
            .ok_or_else(|| "request.tools: expected array".to_string())?;
        for (index, tool) in tools.iter().enumerate() {
            let label = format!("request.tools[{index}]");
            let tool = check_object(tool, &label)?;
            check_string(&tool["name"], &format!("{label}.name"))?;
            if tool.get("input_schema").is_some() && !tool["input_schema"].is_object() {
                return Err(format!("{label}.input_schema: expected object"));
            }
        }
    }
    Ok(())
}

fn check_anthropic_block(block: &Value, label: &str, system_only_text: bool) -> Result<(), String> {
    let block = check_object(block, label)?;
    let kind = block["type"]
        .as_str()
        .ok_or_else(|| format!("{label}.type: expected string"))?;
    if system_only_text && kind != "text" {
        return Err(format!(
            "{label}.type: system content accepts only text, found {kind:?}"
        ));
    }
    if !ANTHROPIC_BLOCK_TYPES.contains(&kind) {
        return Err(format!("{label}.type: unknown block type {kind:?}"));
    }
    match kind {
        "text" => check_string(&block["text"], &format!("{label}.text"))?,
        "image" | "document" => {
            let source = check_object(&block["source"], &format!("{label}.source"))?;
            check_string(&source["type"], &format!("{label}.source.type"))?;
        }
        "thinking" => check_string(&block["thinking"], &format!("{label}.thinking"))?,
        "redacted_thinking" => check_string(&block["data"], &format!("{label}.data"))?,
        "tool_use" => {
            check_string(&block["id"], &format!("{label}.id"))?;
            check_string(&block["name"], &format!("{label}.name"))?;
            check_object(&block["input"], &format!("{label}.input"))?;
        }
        "tool_result" => check_string(&block["tool_use_id"], &format!("{label}.tool_use_id"))?,
        _ => {}
    }
    Ok(())
}

pub fn check_response_shape(format: Format, value: &Value) -> Result<(), String> {
    match format {
        O => check_openai_response(value),
        A => check_anthropic_response(value),
        _ => Ok(()),
    }
}

fn check_openai_response(value: &Value) -> Result<(), String> {
    let map = check_object(value, "response")?;
    check_string(&map["id"], "response.id")?;
    check_string(&map["model"], "response.model")?;
    check_number(&map["created"], "response.created")?;
    check_literal(&map["object"], &["chat.completion"], "response.object")?;
    let choices = map["choices"]
        .as_array()
        .ok_or_else(|| "response.choices: expected array".to_string())?;
    if choices.is_empty() {
        return Err("response.choices: must not be empty".into());
    }
    for (index, choice) in choices.iter().enumerate() {
        let label = format!("response.choices[{index}]");
        let choice = check_object(choice, &label)?;
        check_number(&choice["index"], &format!("{label}.index"))?;
        check_literal(
            &choice["finish_reason"],
            OPENAI_FINISH,
            &format!("{label}.finish_reason"),
        )?;
        if let Some(logprobs) = choice.get("logprobs") {
            if !logprobs.is_null() {
                check_object(logprobs, &format!("{label}.logprobs"))?;
            }
        }
        let message = check_object(&choice["message"], &format!("{label}.message"))?;
        check_literal(
            &message["role"],
            &["assistant"],
            &format!("{label}.message.role"),
        )?;
        if let Some(content) = message.get("content") {
            if !(content.is_string() || content.is_null()) {
                return Err(format!("{label}.message.content: expected string or null"));
            }
        }
        if let Some(refusal) = message.get("refusal") {
            if !(refusal.is_string() || refusal.is_null()) {
                return Err(format!("{label}.message.refusal: expected string or null"));
            }
        }
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
            for (call_index, call) in calls.iter().enumerate() {
                let call_label = format!("{label}.message.tool_calls[{call_index}]");
                let call = check_object(call, &call_label)?;
                check_string(&call["id"], &format!("{call_label}.id"))?;
                match call["type"].as_str() {
                    Some("function") => {
                        let function =
                            check_object(&call["function"], &format!("{call_label}.function"))?;
                        check_string(&function["name"], &format!("{call_label}.function.name"))?;
                        check_string(
                            &function["arguments"],
                            &format!("{call_label}.function.arguments"),
                        )?;
                    }
                    Some("custom") => {
                        let custom =
                            check_object(&call["custom"], &format!("{call_label}.custom"))?;
                        check_string(&custom["name"], &format!("{call_label}.custom.name"))?;
                        check_string(&custom["input"], &format!("{call_label}.custom.input"))?;
                    }
                    other => return Err(format!("{call_label}.type: invalid {other:?}")),
                }
            }
        }
    }
    if let Some(usage) = map.get("usage") {
        if !usage.is_null() {
            let usage = check_object(usage, "response.usage")?;
            for field in ["prompt_tokens", "completion_tokens", "total_tokens"] {
                check_number(&usage[field], &format!("response.usage.{field}"))?;
            }
        }
    }
    if let Some(tier) = map.get("service_tier") {
        if !tier.is_null() {
            check_literal(tier, OPENAI_SERVICE_TIERS, "response.service_tier")?;
        }
    }
    Ok(())
}

fn check_anthropic_response(value: &Value) -> Result<(), String> {
    let map = check_object(value, "response")?;
    check_string(&map["id"], "response.id")?;
    check_string(&map["model"], "response.model")?;
    check_literal(&map["type"], &["message"], "response.type")?;
    check_literal(&map["role"], &["assistant"], "response.role")?;
    let content = map["content"]
        .as_array()
        .ok_or_else(|| "response.content: expected array".to_string())?;
    for (index, block) in content.iter().enumerate() {
        check_anthropic_block(block, &format!("response.content[{index}]"), false)?;
    }
    if let Some(stop_reason) = map.get("stop_reason") {
        if !stop_reason.is_null() {
            check_literal(stop_reason, ANTHROPIC_STOP_REASONS, "response.stop_reason")?;
        }
    }
    if let Some(stop_sequence) = map.get("stop_sequence") {
        if !(stop_sequence.is_string() || stop_sequence.is_null()) {
            return Err("response.stop_sequence: expected string or null".into());
        }
    }
    let usage = check_object(&map["usage"], "response.usage")?;
    check_number(&usage["input_tokens"], "response.usage.input_tokens")?;
    check_number(&usage["output_tokens"], "response.usage.output_tokens")?;
    for field in ["cache_creation_input_tokens", "cache_read_input_tokens"] {
        if let Some(value) = usage.get(field) {
            check_number(value, &format!("response.usage.{field}"))?;
        }
    }
    if let Some(details) = usage.get("output_tokens_details") {
        let details = check_object(details, "response.usage.output_tokens_details")?;
        check_number(
            &details["thinking_tokens"],
            "response.usage.output_tokens_details.thinking_tokens",
        )?;
    }
    if let Some(server) = usage.get("server_tool_use") {
        let server = check_object(server, "response.usage.server_tool_use")?;
        check_number(
            &server["web_search_requests"],
            "response.usage.server_tool_use.web_search_requests",
        )?;
        check_number(
            &server["web_fetch_requests"],
            "response.usage.server_tool_use.web_fetch_requests",
        )?;
    }
    Ok(())
}

pub fn check_output_shape(
    direction: Direction,
    format: Format,
    body: &str,
    is_stream: bool,
) -> Result<(), String> {
    if is_stream {
        return check_stream_shape(format, body);
    }
    let value: Value =
        serde_json::from_str(body).map_err(|error| format!("output is not JSON: {error}"))?;
    if format == O && is_openai_error(&value) || format == A && is_anthropic_error(&value) {
        return check_error_shape(format, &value);
    }
    if direction == IN {
        check_request_shape(format, &value)
    } else {
        check_response_shape(format, &value)
    }
}

pub fn check_stream_shape(format: Format, body: &str) -> Result<(), String> {
    if body.is_empty() {
        return Err("stream output is empty".into());
    }
    let events = parse_sse(body);
    if events.is_empty() {
        return Err("stream output has no frames".into());
    }
    match format {
        O => {
            for (index, (event, data)) in events.iter().enumerate() {
                if event.is_some() {
                    return Err(format!(
                        "chunk[{index}]: OpenAI SSE frames must not carry event names"
                    ));
                }
                if data.trim() == "[DONE]" {
                    if index + 1 != events.len() {
                        return Err(format!("chunk[{index}]: [DONE] must be the last frame"));
                    }
                    continue;
                }
                let value: Value = serde_json::from_str(data)
                    .map_err(|error| format!("chunk[{index}]: invalid JSON: {error}"))?;
                if is_openai_error(&value) {
                    check_error_shape(O, &value)?;
                    continue;
                }
                let map = check_object(&value, &format!("chunk[{index}]"))?;
                check_string(&map["id"], &format!("chunk[{index}].id"))?;
                check_string(&map["model"], &format!("chunk[{index}].model"))?;
                check_number(&map["created"], &format!("chunk[{index}].created"))?;
                check_literal(
                    &map["object"],
                    &["chat.completion.chunk"],
                    &format!("chunk[{index}].object"),
                )?;
                let choices = map["choices"]
                    .as_array()
                    .ok_or_else(|| format!("chunk[{index}].choices: expected array"))?;
                for (choice_index, choice) in choices.iter().enumerate() {
                    let label = format!("chunk[{index}].choices[{choice_index}]");
                    let choice = check_object(choice, &label)?;
                    check_number(&choice["index"], &format!("{label}.index"))?;
                    if let Some(finish) = choice.get("finish_reason") {
                        if !finish.is_null() {
                            check_literal(
                                finish,
                                OPENAI_FINISH,
                                &format!("{label}.finish_reason"),
                            )?;
                        }
                    }
                    if let Some(delta) = choice.get("delta") {
                        let delta = check_object(delta, &format!("{label}.delta"))?;
                        if let Some(role) = delta.get("role") {
                            check_literal(role, OPENAI_ROLES, &format!("{label}.delta.role"))?;
                        }
                        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                            for (call_index, call) in calls.iter().enumerate() {
                                let call_label = format!("{label}.delta.tool_calls[{call_index}]");
                                let call = check_object(call, &call_label)?;
                                check_number(&call["index"], &format!("{call_label}.index"))?;
                                if let Some(id) = call.get("id") {
                                    check_string(id, &format!("{call_label}.id"))?;
                                }
                                if let Some(kind) = call.get("type") {
                                    check_literal(
                                        kind,
                                        &["function"],
                                        &format!("{call_label}.type"),
                                    )?;
                                }
                                if let Some(function) = call.get("function") {
                                    let function =
                                        check_object(function, &format!("{call_label}.function"))?;
                                    if let Some(name) = function.get("name") {
                                        check_string(name, &format!("{call_label}.function.name"))?;
                                    }
                                    if let Some(arguments) = function.get("arguments") {
                                        check_string(
                                            arguments,
                                            &format!("{call_label}.function.arguments"),
                                        )?;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(usage) = map.get("usage") {
                    if !usage.is_null() {
                        let usage = check_object(usage, &format!("chunk[{index}].usage"))?;
                        for field in ["prompt_tokens", "completion_tokens", "total_tokens"] {
                            check_number(&usage[field], &format!("chunk[{index}].usage.{field}"))?;
                        }
                    }
                }
            }
        }
        A => {
            let mut open_blocks: Vec<(u64, String)> = Vec::new();
            let mut finished = false;
            let mut saw_error = false;
            for (index, (event, data)) in events.iter().enumerate() {
                let value: Value = serde_json::from_str(data)
                    .map_err(|error| format!("event[{index}]: invalid JSON: {error}"))?;
                let map = check_object(&value, &format!("event[{index}]"))?;
                let kind = map["type"]
                    .as_str()
                    .ok_or_else(|| format!("event[{index}].type: expected string"))?;
                if !ANTHROPIC_STREAM_TYPES.contains(&kind) {
                    return Err(format!("event[{index}].type: unknown event type {kind:?}"));
                }
                if let Some(name) = event {
                    if name != kind {
                        return Err(format!(
                            "event[{index}]: event name {name:?} != data type {kind:?}"
                        ));
                    }
                }
                if kind == "message_start" && index != 0 {
                    return Err(format!("event[{index}]: message_start must be first"));
                }
                match kind {
                    "error" => {
                        saw_error = true;
                        check_error_shape(A, &value)?;
                    }
                    "message_start" => {
                        let message =
                            check_object(&map["message"], &format!("event[{index}].message"))?;
                        check_string(&message["id"], &format!("event[{index}].message.id"))?;
                        check_string(&message["model"], &format!("event[{index}].message.model"))?;
                        check_literal(
                            &message["type"],
                            &["message"],
                            &format!("event[{index}].message.type"),
                        )?;
                        check_literal(
                            &message["role"],
                            &["assistant"],
                            &format!("event[{index}].message.role"),
                        )?;
                        let usage = check_object(
                            &message["usage"],
                            &format!("event[{index}].message.usage"),
                        )?;
                        check_number(
                            &usage["input_tokens"],
                            &format!("event[{index}].message.usage.input_tokens"),
                        )?;
                        check_number(
                            &usage["output_tokens"],
                            &format!("event[{index}].message.usage.output_tokens"),
                        )?;
                    }
                    "content_block_start" => {
                        let block_index = map["index"]
                            .as_u64()
                            .ok_or_else(|| format!("event[{index}].index: expected integer"))?;
                        let block = check_object(
                            &map["content_block"],
                            &format!("event[{index}].content_block"),
                        )?;
                        let block_type = block["type"].as_str().ok_or_else(|| {
                            format!("event[{index}].content_block.type: expected string")
                        })?;
                        if !ANTHROPIC_BLOCK_TYPES.contains(&block_type) {
                            return Err(format!(
                                "event[{index}]: unknown content block {block_type:?}"
                            ));
                        }
                        open_blocks.push((block_index, block_type.to_string()));
                    }
                    "content_block_delta" => {
                        let delta = check_object(&map["delta"], &format!("event[{index}].delta"))?;
                        let delta_type = delta["type"]
                            .as_str()
                            .ok_or_else(|| format!("event[{index}].delta.type: expected string"))?;
                        if !matches!(
                            delta_type,
                            "text_delta"
                                | "thinking_delta"
                                | "signature_delta"
                                | "input_json_delta"
                                | "citations_delta"
                        ) {
                            return Err(format!(
                                "event[{index}].delta.type: unknown {delta_type:?}"
                            ));
                        }
                    }
                    "content_block_stop" => {
                        let block_index = map["index"]
                            .as_u64()
                            .ok_or_else(|| format!("event[{index}].index: expected integer"))?;
                        if let Some(position) = open_blocks
                            .iter()
                            .position(|(value, _)| *value == block_index)
                        {
                            open_blocks.remove(position);
                        }
                    }
                    "message_delta" => {
                        check_object(&map["delta"], &format!("event[{index}].delta"))?;
                        let usage = check_object(&map["usage"], &format!("event[{index}].usage"))?;
                        check_number(
                            &usage["output_tokens"],
                            &format!("event[{index}].usage.output_tokens"),
                        )?;
                    }
                    "message_stop" => {
                        finished = true;
                        if index + 1 != events.len() {
                            return Err(format!("event[{index}]: message_stop must be last"));
                        }
                    }
                    "ping" => {}
                    _ => {}
                }
            }
            if !finished && !saw_error {
                return Err("stream has neither message_stop nor error".into());
            }
            if !open_blocks.is_empty() && !saw_error {
                return Err(format!("stream ended with unclosed blocks {open_blocks:?}"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Run `convert` and catch a panic, returning the panic payload as a string.
pub fn catch_convert(
    dir: Direction,
    from: Format,
    to: Format,
    body: &str,
) -> Result<Result<ConversionOutput, Error>, String> {
    catch_unwind(AssertUnwindSafe(|| nazgul::convert(dir, from, to, body)))
        .map_err(|payload| panic_payload(payload))
}

pub fn panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}
