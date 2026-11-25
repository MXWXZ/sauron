//! Shared support for the test suite.
//!
//! This module is the common protocol-support layer: conversion wrappers, SSE
//! parsing, loss assertions, fixtures and independent wire-format validators.
//! It is used by the protocol/spec/streaming tests.
//!
//! The two independent validator modules are located next to this module in
//! `audit_spec.rs` and `audit_sdk.rs`. They are included only by their own test
//! targets and are intentionally independent of the shared validators so they
//! can catch mistakes in them.
//!
//! The validators in this module are independent reference implementations of
//! the official wire formats:
//!
//! * OpenAI Chat Completions — `POST /chat/completions` request, non-streaming
//!   `chat.completion` response and `chat.completion.chunk` stream, as defined by
//!   the `openai` Python SDK types (`completion_create_params.py`,
//!   `chat_completion.py`, `chat_completion_chunk.py`, ...).
//! * Anthropic Messages — `POST /v1/messages` request, `message` response and the
//!   raw SSE event stream, as defined by the `@anthropic-ai/sdk` types
//!   (`MessageCreateParams`, `Message`, `RawMessageStreamEvent`, ...).
//!
//! They are deliberately strict: unknown keys, wrong types, out-of-range values
//! and malformed streams fail the test. Fields that exist only in the
//! 2023-06-01 Anthropic surface (the sampling parameters) are accepted with a
//! comment, because the OpenAI side of the conversion requires them.
#![allow(dead_code)]
// The null checks below are kept separate from their `if let` guards: every
// assertion carries its own message and the explicit shape mirrors the wire
// schema (a present-but-null field is distinct from an absent one).
#![allow(clippy::collapsible_if)]

use nazgul::{
    ConversionOptions, ConversionOutput, Direction, Format, Loss, LossKind, StreamConverter,
    StreamUsage, ThinkingField, convert, convert_with_options,
};
use serde_json::{Map, Value, json};

pub const OPENAI: Format = Format::OpenAiChatCompletions;
pub const ANTHROPIC: Format = Format::AnthropicMessages;
pub const RESPONSES: Format = Format::OpenAiResponses;

pub mod responses;

// ---------------------------------------------------------------------------
// Conversion helpers
// ---------------------------------------------------------------------------

pub fn options() -> ConversionOptions {
    ConversionOptions::default()
}

/// Options matching a client that requested `stream_options.include_usage`.
pub fn include_usage_options() -> ConversionOptions {
    ConversionOptions {
        stream_usage: StreamUsage::Include,
        ..options()
    }
}

pub fn options_with(thinking: ThinkingField, strict: bool) -> ConversionOptions {
    ConversionOptions {
        thinking,
        strict,
        ..ConversionOptions::default()
    }
}

fn to_text(body: &Value) -> String {
    match body {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn convert_input(from: Format, to: Format, body: &Value) -> (Value, Vec<Loss>) {
    convert_input_with(from, to, body, &options())
}

pub fn convert_input_with(
    from: Format,
    to: Format,
    body: &Value,
    options: &ConversionOptions,
) -> (Value, Vec<Loss>) {
    let output = convert_with_options(Direction::Input, from, to, &to_text(body), options)
        .expect("input conversion should succeed");
    let value = serde_json::from_str(&output.body).expect("converted input must be JSON");
    (value, output.losses)
}

pub fn convert_output(from: Format, to: Format, body: &Value) -> (Value, Vec<Loss>) {
    convert_output_with(from, to, body, &options())
}

pub fn convert_output_with(
    from: Format,
    to: Format,
    body: &Value,
    options: &ConversionOptions,
) -> (Value, Vec<Loss>) {
    let output = convert_with_options(Direction::Output, from, to, &to_text(body), options)
        .expect("output conversion should succeed");
    let value = serde_json::from_str(&output.body).expect("converted output must be JSON");
    (value, output.losses)
}

pub fn convert_input_error(from: Format, to: Format, body: &Value) -> nazgul::Error {
    convert_with_options(Direction::Input, from, to, &to_text(body), &options())
        .expect_err("input conversion should fail")
}

pub fn convert_output_error(from: Format, to: Format, body: &Value) -> nazgul::Error {
    convert_with_options(Direction::Output, from, to, &to_text(body), &options())
        .expect_err("output conversion should fail")
}

/// Convert a string body and return the whole [`ConversionOutput`].
pub fn convert_input_output(from: Format, to: Format, body: &str) -> ConversionOutput {
    convert(Direction::Input, from, to, body).expect("input conversion should succeed")
}

/// Convert a string body and return the whole [`ConversionOutput`].
pub fn convert_output_output(from: Format, to: Format, body: &str) -> ConversionOutput {
    convert(Direction::Output, from, to, body).expect("output conversion should succeed")
}

pub fn json_body(output: &ConversionOutput) -> Value {
    serde_json::from_str(&output.body).expect("converted body must be JSON")
}

pub fn loss_paths(losses: &[Loss]) -> Vec<&str> {
    losses.iter().map(|loss| loss.path.as_str()).collect()
}

/// Whether a loss with exactly this path and kind was reported.
pub fn has_loss(losses: &[Loss], path: &str, kind: LossKind) -> bool {
    losses
        .iter()
        .any(|loss| loss.path == path && loss.kind == kind)
}

/// Convert an SSE body as one chunk, then flush. Returns the output text and
/// the accumulated losses.
pub fn convert_stream(
    from: Format,
    to: Format,
    body: &str,
    options: &ConversionOptions,
) -> (String, Vec<Loss>) {
    convert_stream_result(from, to, body, options).expect("stream conversion should succeed")
}

/// [`convert_stream`] with owned options, for tests that build options inline.
pub fn convert_stream_with_options(
    from: Format,
    to: Format,
    body: &str,
    options: ConversionOptions,
) -> (String, Vec<Loss>) {
    convert_stream(from, to, body, &options)
}

/// Fallible variant of [`convert_stream`].
pub fn convert_stream_result(
    from: Format,
    to: Format,
    body: &str,
    options: &ConversionOptions,
) -> Result<(String, Vec<Loss>), nazgul::Error> {
    let mut converter = StreamConverter::new(Direction::Output, from, to, options.clone())
        .expect("stream converter");
    let mut output = converter.push(body.as_bytes())?;
    output.push_str(&converter.finish()?);
    Ok((output, converter.take_losses()))
}

/// Convert an SSE body fed byte-by-byte (worst-case network chunking).
pub fn convert_stream_bytewise(
    from: Format,
    to: Format,
    body: &str,
    options: &ConversionOptions,
) -> (String, Vec<Loss>) {
    let mut converter = StreamConverter::new(Direction::Output, from, to, options.clone())
        .expect("stream converter");
    let mut output = String::new();
    for byte in body.as_bytes() {
        output.push_str(&converter.push(&[*byte]).expect("push byte"));
    }
    output.push_str(&converter.finish().expect("finish"));
    (output, converter.take_losses())
}

// ---------------------------------------------------------------------------
// SSE parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub event: Option<String>,
    pub data: String,
}

/// Parse SSE text tolerantly: accepts LF/CRLF/CR, comments, multiple `data:`
/// lines, optional space after the colon and a missing trailing blank line.
pub fn parse_sse(text: &str) -> Vec<Frame> {
    let normalized = if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let mut frames = Vec::new();
    let mut event = None;
    let mut data = Vec::new();
    let mut flush = |event: &mut Option<String>, data: &mut Vec<String>| {
        if !data.is_empty() {
            frames.push(Frame {
                event: event.take(),
                data: data.join("\n"),
            });
        } else {
            *event = None;
        }
        data.clear();
    };
    for line in normalized.split('\n') {
        if line.is_empty() {
            flush(&mut event, &mut data);
            continue;
        }
        if line.starts_with(':') {
            continue; // comment / keep-alive
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => event = Some(value.to_owned()),
            "data" => data.push(value.to_owned()),
            "id" | "retry" => {}
            _ => panic!("unknown SSE field {field:?} in {line:?}"),
        }
    }
    flush(&mut event, &mut data);
    frames
}

/// JSON frames of a converted stream. `[DONE]` is returned as its own frame
/// with `event == None` and `data == Value::String("[DONE]")`.
pub fn json_frames(text: &str) -> Vec<(Option<String>, Value)> {
    parse_sse(text)
        .into_iter()
        .map(|frame| {
            let value = if frame.data.trim() == "[DONE]" {
                Value::String("[DONE]".into())
            } else {
                serde_json::from_str(&frame.data).unwrap_or_else(|error| {
                    panic!("frame data is not JSON: {error}: {:?}", frame.data)
                })
            };
            (frame.event, value)
        })
        .collect()
}

/// [`json_frames`] without the OpenAI `[DONE]` sentinel.
pub fn json_frames_without_done(text: &str) -> Vec<(Option<String>, Value)> {
    json_frames(text)
        .into_iter()
        .filter(|(_, value)| value.as_str() != Some("[DONE]"))
        .collect()
}

/// Build one SSE frame with an `event:` name.
pub fn event_frame(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {}\n\n", data)
}

/// Build one anonymous SSE frame (OpenAI style).
pub fn data_frame(data: &Value) -> String {
    format!("data: {}\n\n", data)
}

// ---------------------------------------------------------------------------
// Loss assertions
// ---------------------------------------------------------------------------

pub fn describe_losses(losses: &[Loss]) -> String {
    losses
        .iter()
        .map(|loss| {
            format!(
                "[{:?}] {}: {}{}",
                loss.kind,
                loss.path,
                loss.description,
                loss.value
                    .as_ref()
                    .map(|value| format!(" (value {value})"))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n    ")
}

/// Assert that every expected `(path, kind)` pair is reported.
pub fn expect_losses(losses: &[Loss], expected: &[(&str, LossKind)]) {
    for (path, kind) in expected {
        assert!(
            losses
                .iter()
                .any(|loss| loss.path == *path && loss.kind == *kind),
            "missing loss ({path}, {kind:?}); reported losses:\n    {}",
            describe_losses(losses)
        );
    }
}

/// Assert that no loss is reported at exactly one of `paths` (or below it).
pub fn expect_no_losses(losses: &[Loss], paths: &[&str]) {
    for loss in losses {
        for path in paths {
            let below = loss.path == *path || loss.path.starts_with(&format!("{path}/"));
            assert!(
                !below,
                "unexpected loss ({}, {:?}): {}",
                loss.path, loss.kind, loss.description
            );
        }
    }
}

/// Assert that some loss reports the field named `suffix` with the given kind.
/// Accepts both an exact path and a path ending in `/suffix`; used where the
/// emitter's path prefix is not what this test is about.
pub fn expect_loss_for(losses: &[Loss], suffix: &str, kind: LossKind) {
    assert!(
        losses.iter().any(|loss| {
            loss.kind == kind && (loss.path == suffix || loss.path.ends_with(&format!("/{suffix}")))
        }),
        "missing a {kind:?} loss for field {suffix:?}; reported losses:\n    {}",
        describe_losses(losses)
    );
}

/// Assert that at least one loss of the given kind is reported.
pub fn expect_loss_kind(losses: &[Loss], kind: LossKind) {
    assert!(
        losses.iter().any(|loss| loss.kind == kind),
        "missing a {kind:?} loss; reported losses:\n    {}",
        describe_losses(losses)
    );
}

// ---------------------------------------------------------------------------
// JSON shape helpers
// ---------------------------------------------------------------------------

pub fn object<'a>(value: &'a Value, path: &str) -> &'a Map<String, Value> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("{path}: expected object, found {value}"))
}

pub fn array<'a>(value: &'a Value, path: &str) -> &'a Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("{path}: expected array, found {value}"))
}

pub fn string<'a>(value: &'a Value, path: &str) -> &'a str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{path}: expected string, found {value}"))
}

pub fn boolean(value: &Value, path: &str) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| panic!("{path}: expected boolean, found {value}"))
}

pub fn integer(value: &Value, path: &str) -> i64 {
    value
        .as_i64()
        .unwrap_or_else(|| panic!("{path}: expected integer, found {value}"))
}

pub fn number(value: &Value, path: &str) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("{path}: expected number, found {value}"))
}

pub fn one_of(value: &Value, allowed: &[&str], path: &str) -> String {
    let text = string(value, path);
    assert!(
        allowed.contains(&text),
        "{path}: {text:?} is not one of {allowed:?}"
    );
    text.to_owned()
}

/// Assert every key in `map` is in `allowed` and every `required` key exists.
pub fn keys(map: &Map<String, Value>, allowed: &[&str], required: &[&str], path: &str) {
    for key in map.keys() {
        assert!(
            allowed.contains(&key.as_str()),
            "{path}: unexpected key {key:?} (allowed: {allowed:?})"
        );
    }
    for key in required {
        assert!(
            map.contains_key(*key),
            "{path}: missing required key {key:?}"
        );
    }
}

fn optional_string(map: &Map<String, Value>, key: &str, path: &str) {
    if let Some(value) = map.get(key) {
        if !value.is_null() {
            string(value, &format!("{path}/{key}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic RNG for fuzz tests
// ---------------------------------------------------------------------------

/// Small xorshift64* generator; deterministic across platforms and runs.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

// ---------------------------------------------------------------------------
// Anthropic request validator
// ---------------------------------------------------------------------------

const ANTHROPIC_REQUEST_KEYS: &[&str] = &[
    "model",
    "messages",
    "max_tokens",
    "cache_control",
    "container",
    "diagnostics",
    "inference_geo",
    "metadata",
    "output_config",
    "service_tier",
    "speed",
    "stop_sequences",
    "stream",
    "system",
    "thinking",
    "tool_choice",
    "tools",
    "user_profile_id",
    "workspace_id",
    // Sampling parameters: part of the 2023-06-01 surface, still accepted by
    // Anthropic-compatible providers and required to carry OpenAI's values.
    "temperature",
    "top_p",
    "top_k",
];

const ANTHROPIC_USER_BLOCK_TYPES: &[&str] =
    &["text", "image", "document", "tool_result", "search_result"];

const ANTHROPIC_ASSISTANT_BLOCK_TYPES: &[&str] = &[
    "text",
    "thinking",
    "redacted_thinking",
    "tool_use",
    "server_tool_use",
    "web_search_tool_result",
    "web_fetch_tool_result",
    "code_execution_tool_result",
    "bash_code_execution_tool_result",
    "text_editor_code_execution_tool_result",
    "tool_search_tool_result",
    "container_upload",
];

const ANTHROPIC_IMAGE_MEDIA_TYPES: &[&str] =
    &["image/jpeg", "image/png", "image/gif", "image/webp"];

pub fn validate_anthropic_request(value: &Value) {
    let map = object(value, "");
    keys(
        map,
        ANTHROPIC_REQUEST_KEYS,
        &["model", "messages", "max_tokens"],
        "",
    );
    string(map.get("model").unwrap(), "/model");
    integer(map.get("max_tokens").unwrap(), "/max_tokens");
    if let Some(stream) = map.get("stream") {
        boolean(stream, "/stream");
    }
    if let Some(temperature) = map.get("temperature") {
        let temperature = number(temperature, "/temperature");
        assert!(
            (0.0..=2.0).contains(&temperature),
            "/temperature out of range"
        );
    }
    if let Some(top_p) = map.get("top_p") {
        let top_p = number(top_p, "/top_p");
        assert!((0.0..=1.0).contains(&top_p), "/top_p out of range");
    }
    if let Some(top_k) = map.get("top_k") {
        assert!(integer(top_k, "/top_k") > 0, "/top_k must be positive");
    }
    if let Some(stops) = map.get("stop_sequences") {
        for (index, stop) in array(stops, "/stop_sequences").iter().enumerate() {
            let text = string(stop, &format!("/stop_sequences/{index}"));
            assert!(
                !text.is_empty(),
                "/stop_sequences/{index} must be non-empty"
            );
        }
    }
    if let Some(system) = map.get("system") {
        match system {
            Value::String(_) => {}
            Value::Array(blocks) => {
                for (index, block) in blocks.iter().enumerate() {
                    validate_anthropic_block(block, &format!("/system/{index}"));
                    assert_eq!(
                        string(&block["type"], "type"),
                        "text",
                        "/system blocks must be text blocks"
                    );
                    assert_request_text_non_empty(block, &format!("/system/{index}"));
                }
            }
            other => panic!("/system: unexpected value {other}"),
        }
    }
    if let Some(metadata) = map.get("metadata") {
        let metadata = object(metadata, "/metadata");
        keys(metadata, &["user_id"], &[], "/metadata");
        optional_string(metadata, "user_id", "/metadata");
    }
    if let Some(config) = map.get("output_config") {
        let config = object(config, "/output_config");
        keys(config, &["effort", "format"], &[], "/output_config");
        if let Some(effort) = config.get("effort") {
            one_of(
                effort,
                &["low", "medium", "high", "xhigh", "max"],
                "/output_config/effort",
            );
        }
        if let Some(format) = config.get("format") {
            if !format.is_null() {
                let format = object(format, "/output_config/format");
                keys(
                    format,
                    &["type", "schema"],
                    &["type", "schema"],
                    "/output_config/format",
                );
                one_of(
                    &format["type"],
                    &["json_schema"],
                    "/output_config/format/type",
                );
                object(&format["schema"], "/output_config/format/schema");
            }
        }
    }
    if let Some(tier) = map.get("service_tier") {
        one_of(tier, &["auto", "standard_only"], "/service_tier");
    }
    if let Some(speed) = map.get("speed") {
        if !speed.is_null() {
            one_of(speed, &["standard", "fast"], "/speed");
        }
    }
    if let Some(cache) = map.get("cache_control") {
        if !cache.is_null() {
            validate_cache_control(cache, "/cache_control");
        }
    }
    if let Some(thinking) = map.get("thinking") {
        if !thinking.is_null() {
            let thinking = object(thinking, "/thinking");
            let kind = one_of(
                thinking.get("type").expect("/thinking/type"),
                &["enabled", "disabled", "adaptive", "between_tools"],
                "/thinking/type",
            );
            match kind.as_str() {
                "enabled" => {
                    keys(
                        thinking,
                        &["type", "budget_tokens", "display"],
                        &["budget_tokens"],
                        "/thinking",
                    );
                    let budget = integer(&thinking["budget_tokens"], "/thinking/budget_tokens");
                    assert!(budget >= 1024, "/thinking/budget_tokens must be >= 1024");
                }
                "adaptive" | "between_tools" => {
                    keys(thinking, &["type", "display"], &[], "/thinking");
                }
                _ => {
                    keys(thinking, &["type", "display"], &[], "/thinking");
                }
            }
            if let Some(display) = thinking.get("display") {
                if !display.is_null() {
                    one_of(display, &["summarized", "omitted"], "/thinking/display");
                }
            }
        }
    }
    if let Some(choice) = map.get("tool_choice") {
        if !choice.is_null() {
            let choice = object(choice, "/tool_choice");
            let kind = one_of(
                choice.get("type").expect("/tool_choice/type"),
                &["auto", "any", "tool", "none"],
                "/tool_choice/type",
            );
            match kind.as_str() {
                "tool" => {
                    keys(
                        choice,
                        &["type", "name", "disable_parallel_tool_use"],
                        &["name"],
                        "/tool_choice",
                    );
                    string(&choice["name"], "/tool_choice/name");
                }
                "none" => {
                    keys(
                        choice,
                        &["type", "name", "disable_parallel_tool_use"],
                        &[],
                        "/tool_choice",
                    );
                }
                _ => {
                    keys(
                        choice,
                        &["type", "name", "disable_parallel_tool_use"],
                        &[],
                        "/tool_choice",
                    );
                }
            }
            if let Some(disable) = choice.get("disable_parallel_tool_use") {
                boolean(disable, "/tool_choice/disable_parallel_tool_use");
            }
        }
    }
    if let Some(tools) = map.get("tools") {
        for (index, tool) in array(tools, "/tools").iter().enumerate() {
            validate_anthropic_tool(tool, &format!("/tools/{index}"));
        }
    }
    let messages = array(map.get("messages").unwrap(), "/messages");
    assert!(!messages.is_empty(), "/messages must not be empty");
    for (index, message) in messages.iter().enumerate() {
        validate_anthropic_message_param(message, &format!("/messages/{index}"));
    }
}

fn validate_cache_control(value: &Value, path: &str) {
    let map = object(value, path);
    keys(map, &["type", "ttl"], &["type"], path);
    one_of(&map["type"], &["ephemeral"], &format!("{path}/type"));
    if let Some(ttl) = map.get("ttl") {
        one_of(ttl, &["5m", "1h"], &format!("{path}/ttl"));
    }
}

/// In a *request*, every `TextBlockParam.text` must be non-empty
/// (`minLength: 1`). Response text blocks have no such constraint.
fn assert_request_text_non_empty(block: &Value, path: &str) {
    if block["type"] == "text" {
        let text = string(&block["text"], &format!("{path}/text"));
        assert!(
            !text.is_empty(),
            "{path}/text must not be empty (request TextBlockParam minLength 1)"
        );
    }
}

fn validate_anthropic_message_param(value: &Value, path: &str) {
    let map = object(value, path);
    keys(map, &["role", "content"], &["role", "content"], path);
    let role = one_of(
        &map["role"],
        &["user", "assistant", "system"],
        &format!("{path}/role"),
    );
    if role == "system" {
        match &map["content"] {
            Value::String(_) => {}
            Value::Array(blocks) => {
                for (index, block) in blocks.iter().enumerate() {
                    validate_anthropic_block(block, &format!("{path}/content/{index}"));
                    assert_eq!(
                        string(&block["type"], "type"),
                        "text",
                        "{path}: system blocks must be text"
                    );
                    assert_request_text_non_empty(block, &format!("{path}/content/{index}"));
                }
            }
            other => panic!("{path}/content: unexpected value {other}"),
        }
        return;
    }
    match &map["content"] {
        Value::String(_) => {}
        Value::Array(blocks) => {
            assert!(!blocks.is_empty(), "{path}/content must not be empty");
            for (index, block) in blocks.iter().enumerate() {
                let block_path = format!("{path}/content/{index}");
                validate_anthropic_block(block, &block_path);
                assert_request_text_non_empty(block, &block_path);
                let kind = string(&block["type"], &format!("{block_path}/type"));
                let allowed = if role == "user" {
                    ANTHROPIC_USER_BLOCK_TYPES
                } else {
                    ANTHROPIC_ASSISTANT_BLOCK_TYPES
                };
                assert!(
                    allowed.contains(&kind),
                    "{block_path}: block type {kind:?} is not allowed in a {role} message"
                );
            }
        }
        other => panic!("{path}/content: unexpected value {other}"),
    }
}

fn validate_anthropic_block(value: &Value, path: &str) {
    let map = object(value, path);
    let kind = string(
        map.get("type").expect("block type"),
        &format!("{path}/type"),
    );
    match kind {
        "text" => {
            keys(
                map,
                &["type", "text", "cache_control", "citations"],
                &["type", "text"],
                path,
            );
            string(&map["text"], &format!("{path}/text"));
            if let Some(cache) = map.get("cache_control") {
                if !cache.is_null() {
                    validate_cache_control(cache, &format!("{path}/cache_control"));
                }
            }
        }
        "image" => {
            keys(
                map,
                &["type", "source", "cache_control", "transformations"],
                &["type", "source"],
                path,
            );
            let source = object(&map["source"], &format!("{path}/source"));
            match one_of(
                source.get("type").expect("source type"),
                &["base64", "url", "file"],
                &format!("{path}/source/type"),
            )
            .as_str()
            {
                "base64" => {
                    keys(
                        source,
                        &["type", "media_type", "data"],
                        &["type", "media_type", "data"],
                        &format!("{path}/source"),
                    );
                    one_of(
                        &source["media_type"],
                        ANTHROPIC_IMAGE_MEDIA_TYPES,
                        &format!("{path}/source/media_type"),
                    );
                    let data = string(&source["data"], &format!("{path}/source/data"));
                    assert!(
                        !data.starts_with("data:"),
                        "{path}/source/data must be raw base64, not a data URL"
                    );
                }
                "url" => {
                    keys(
                        source,
                        &["type", "url"],
                        &["type", "url"],
                        &format!("{path}/source"),
                    );
                    string(&source["url"], &format!("{path}/source/url"));
                }
                _ => {
                    keys(
                        source,
                        &["type", "file_id"],
                        &["type", "file_id"],
                        &format!("{path}/source"),
                    );
                    string(&source["file_id"], &format!("{path}/source/file_id"));
                }
            }
            if let Some(cache) = map.get("cache_control") {
                if !cache.is_null() {
                    validate_cache_control(cache, &format!("{path}/cache_control"));
                }
            }
        }
        "document" => {
            keys(
                map,
                &[
                    "type",
                    "source",
                    "cache_control",
                    "citations",
                    "context",
                    "title",
                ],
                &["type", "source"],
                path,
            );
            let source = object(&map["source"], &format!("{path}/source"));
            match one_of(
                source.get("type").expect("source type"),
                &["base64", "text", "content", "url", "file"],
                &format!("{path}/source/type"),
            )
            .as_str()
            {
                "base64" => {
                    keys(
                        source,
                        &["type", "media_type", "data"],
                        &["type", "media_type", "data"],
                        &format!("{path}/source"),
                    );
                    one_of(
                        &source["media_type"],
                        &["application/pdf"],
                        &format!("{path}/source/media_type"),
                    );
                    let data = string(&source["data"], &format!("{path}/source/data"));
                    assert!(
                        !data.starts_with("data:"),
                        "{path}/source/data must be raw base64"
                    );
                }
                "text" => {
                    keys(
                        source,
                        &["type", "media_type", "data"],
                        &["type", "data"],
                        &format!("{path}/source"),
                    );
                    string(&source["data"], &format!("{path}/source/data"));
                }
                "content" => {
                    keys(
                        source,
                        &["type", "content"],
                        &["type", "content"],
                        &format!("{path}/source"),
                    );
                    match &source["content"] {
                        Value::String(text) => {
                            assert!(!text.is_empty(), "{path}/source/content must not be empty")
                        }
                        Value::Array(blocks) => {
                            assert!(
                                !blocks.is_empty(),
                                "{path}/source/content must not be empty"
                            );
                            for (index, block) in blocks.iter().enumerate() {
                                validate_anthropic_block(
                                    block,
                                    &format!("{path}/source/content/{index}"),
                                );
                                assert_request_text_non_empty(
                                    block,
                                    &format!("{path}/source/content/{index}"),
                                );
                                let kind = string(&block["type"], "type");
                                assert!(
                                    kind == "text" || kind == "image",
                                    "{path}/source/content/{index}: only text/image blocks are valid here"
                                );
                            }
                        }
                        other => panic!("{path}/source/content: unexpected value {other}"),
                    }
                }
                "url" => {
                    keys(
                        source,
                        &["type", "url"],
                        &["type", "url"],
                        &format!("{path}/source"),
                    );
                    string(&source["url"], &format!("{path}/source/url"));
                }
                _ => {
                    keys(
                        source,
                        &["type", "file_id"],
                        &["type", "file_id"],
                        &format!("{path}/source"),
                    );
                    string(&source["file_id"], &format!("{path}/source/file_id"));
                }
            }
            if let Some(cache) = map.get("cache_control") {
                if !cache.is_null() {
                    validate_cache_control(cache, &format!("{path}/cache_control"));
                }
            }
            if let Some(context) = map.get("context") {
                if !context.is_null() {
                    let context = string(context, &format!("{path}/context"));
                    assert!(!context.is_empty(), "{path}/context must not be empty");
                }
            }
            if let Some(title) = map.get("title") {
                if !title.is_null() {
                    let title = string(title, &format!("{path}/title"));
                    assert!(!title.is_empty(), "{path}/title must not be empty");
                }
            }
            if let Some(citations) = map.get("citations") {
                if !citations.is_null() {
                    let citations = object(citations, &format!("{path}/citations"));
                    keys(citations, &["enabled"], &[], &format!("{path}/citations"));
                    if let Some(enabled) = citations.get("enabled") {
                        boolean(enabled, &format!("{path}/citations/enabled"));
                    }
                }
            }
        }
        "tool_use" => {
            keys(
                map,
                &[
                    "type",
                    "id",
                    "name",
                    "input",
                    "cache_control",
                    "caller",
                    "toolset_name",
                ],
                &["type", "id", "name", "input"],
                path,
            );
            let id = string(&map["id"], &format!("{path}/id"));
            assert!(
                !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{path}/id {id:?} does not match ^[a-zA-Z0-9_-]+$"
            );
            string(&map["name"], &format!("{path}/name"));
            object(&map["input"], &format!("{path}/input"));
        }
        "tool_result" => {
            keys(
                map,
                &[
                    "type",
                    "tool_use_id",
                    "content",
                    "is_error",
                    "cache_control",
                    "toolset_name",
                ],
                &["type", "tool_use_id"],
                path,
            );
            string(&map["tool_use_id"], &format!("{path}/tool_use_id"));
            if let Some(content) = map.get("content") {
                if !content.is_null() {
                    match content {
                        Value::String(_) => {}
                        Value::Array(blocks) => {
                            for (index, block) in blocks.iter().enumerate() {
                                validate_anthropic_block(block, &format!("{path}/content/{index}"));
                                assert_request_text_non_empty(
                                    block,
                                    &format!("{path}/content/{index}"),
                                );
                                let kind = string(&block["type"], "type");
                                assert!(
                                    [
                                        "text",
                                        "image",
                                        "search_result",
                                        "document",
                                        "tool_reference"
                                    ]
                                    .contains(&kind),
                                    "{path}/content/{index}: block type {kind:?} is not valid in tool_result content"
                                );
                            }
                        }
                        other => panic!("{path}/content: unexpected value {other}"),
                    }
                }
            }
            if let Some(is_error) = map.get("is_error") {
                if !is_error.is_null() {
                    boolean(is_error, &format!("{path}/is_error"));
                }
            }
        }
        "thinking" => {
            keys(
                map,
                &["type", "thinking", "signature"],
                &["type", "thinking", "signature"],
                path,
            );
            string(&map["thinking"], &format!("{path}/thinking"));
            string(&map["signature"], &format!("{path}/signature"));
        }
        "redacted_thinking" => {
            keys(map, &["type", "data"], &["type", "data"], path);
            string(&map["data"], &format!("{path}/data"));
        }
        "search_result" => {
            keys(
                map,
                &[
                    "type",
                    "source",
                    "title",
                    "content",
                    "cache_control",
                    "citations",
                ],
                &["type", "source", "title", "content"],
                path,
            );
            string(&map["source"], &format!("{path}/source"));
            string(&map["title"], &format!("{path}/title"));
            for (index, block) in array(&map["content"], &format!("{path}/content"))
                .iter()
                .enumerate()
            {
                validate_anthropic_block(block, &format!("{path}/content/{index}"));
                assert_request_text_non_empty(block, &format!("{path}/content/{index}"));
            }
        }
        "server_tool_use" => {
            keys(
                map,
                &["type", "id", "name", "input", "caller", "kind"],
                &["type", "id", "name", "input"],
                path,
            );
        }
        "web_search_tool_result"
        | "web_fetch_tool_result"
        | "code_execution_tool_result"
        | "bash_code_execution_tool_result"
        | "text_editor_code_execution_tool_result"
        | "tool_search_tool_result" => {
            assert!(
                map.contains_key("tool_use_id") || map.contains_key("tool_search_id"),
                "{path}: missing tool_use_id"
            );
        }
        "container_upload" => {
            keys(map, &["type", "file_id"], &["type", "file_id"], path);
        }
        other => panic!("{path}: unknown Anthropic block type {other:?}"),
    }
}

fn validate_anthropic_tool(value: &Value, path: &str) {
    let map = object(value, path);
    match map.get("type") {
        None | Some(Value::Null) => {
            keys(
                map,
                &[
                    "name",
                    "description",
                    "input_schema",
                    "strict",
                    "cache_control",
                    "allowed_callers",
                    "defer_loading",
                    "eager_input_streaming",
                    "input_examples",
                ],
                &["name", "input_schema"],
                path,
            );
        }
        Some(Value::String(kind)) if kind == "custom" => {
            keys(
                map,
                &[
                    "type",
                    "name",
                    "description",
                    "input_schema",
                    "strict",
                    "cache_control",
                    "allowed_callers",
                    "defer_loading",
                    "eager_input_streaming",
                    "input_examples",
                ],
                &["name", "input_schema"],
                path,
            );
        }
        Some(Value::String(_)) => {
            // Server tool: its definition is opaque here, but it must be an object.
            assert!(
                map.contains_key("name") || map.contains_key("type"),
                "{path}: server tool without name"
            );
        }
        Some(other) => panic!("{path}/type: unexpected value {other}"),
    }
    if let Some(schema) = map.get("input_schema") {
        let schema = object(schema, &format!("{path}/input_schema"));
        assert_eq!(
            schema.get("type").and_then(Value::as_str),
            Some("object"),
            "{path}/input_schema: top-level `type` must be \"object\""
        );
    }
}

// ---------------------------------------------------------------------------
// OpenAI request validator
// ---------------------------------------------------------------------------

const OPENAI_SERVICE_TIERS: &[&str] = &["auto", "default", "flex", "scale", "priority", "fast"];

const OPENAI_REQUEST_KEYS: &[&str] = &[
    "messages",
    "model",
    "audio",
    "frequency_penalty",
    "function_call",
    "functions",
    "logit_bias",
    "logprobs",
    "max_completion_tokens",
    "max_tokens",
    "metadata",
    "modalities",
    "moderation",
    "n",
    "parallel_tool_calls",
    "prediction",
    "presence_penalty",
    "prompt_cache_key",
    "prompt_cache_options",
    "prompt_cache_retention",
    "reasoning_effort",
    "response_format",
    "safety_identifier",
    "seed",
    "service_tier",
    "stop",
    "store",
    "stream",
    "stream_options",
    "temperature",
    "tool_choice",
    "tools",
    "top_logprobs",
    "top_p",
    "user",
    "verbosity",
    "web_search_options",
    // Non-standard reasoning extensions recognised by nazgul.
    "reasoning_content",
    "reasoning",
];

pub fn validate_openai_request(value: &Value) {
    let map = object(value, "");
    keys(map, OPENAI_REQUEST_KEYS, &["model", "messages"], "");
    string(map.get("model").unwrap(), "/model");
    if let Some(temperature) = map.get("temperature") {
        if !temperature.is_null() {
            let temperature = number(temperature, "/temperature");
            assert!(
                (0.0..=2.0).contains(&temperature),
                "/temperature out of range"
            );
        }
    }
    if let Some(top_p) = map.get("top_p") {
        if !top_p.is_null() {
            let top_p = number(top_p, "/top_p");
            assert!((0.0..=1.0).contains(&top_p), "/top_p out of range");
        }
    }
    if let Some(max) = map.get("max_completion_tokens") {
        if !max.is_null() {
            assert!(
                integer(max, "/max_completion_tokens") >= 1,
                "/max_completion_tokens must be >= 1"
            );
        }
    }
    if let Some(max) = map.get("max_tokens") {
        if !max.is_null() {
            assert!(integer(max, "/max_tokens") >= 1, "/max_tokens must be >= 1");
        }
    }
    if let Some(stop) = map.get("stop") {
        if !stop.is_null() {
            match stop {
                Value::String(text) => assert!(!text.is_empty(), "/stop must not be empty"),
                Value::Array(items) => {
                    assert!(
                        !items.is_empty() && items.len() <= 4,
                        "/stop must have 1..=4 entries"
                    );
                    for (index, item) in items.iter().enumerate() {
                        assert!(
                            !string(item, &format!("/stop/{index}")).is_empty(),
                            "/stop entries must be non-empty"
                        );
                    }
                }
                other => panic!("/stop: unexpected value {other}"),
            }
        }
    }
    if let Some(effort) = map.get("reasoning_effort") {
        if !effort.is_null() {
            one_of(
                effort,
                &["none", "minimal", "low", "medium", "high", "xhigh", "max"],
                "/reasoning_effort",
            );
        }
    }
    if let Some(tier) = map.get("service_tier") {
        if !tier.is_null() {
            one_of(tier, OPENAI_SERVICE_TIERS, "/service_tier");
        }
    }
    if let Some(n) = map.get("n") {
        if !n.is_null() {
            assert!(integer(n, "/n") >= 1, "/n must be >= 1");
        }
    }
    if let Some(stream) = map.get("stream") {
        if !stream.is_null() {
            boolean(stream, "/stream");
        }
    }
    if let Some(options) = map.get("stream_options") {
        if !options.is_null() {
            let options = object(options, "/stream_options");
            keys(
                options,
                &["include_usage", "include_obfuscation"],
                &[],
                "/stream_options",
            );
            for key in ["include_usage", "include_obfuscation"] {
                if let Some(value) = options.get(key) {
                    if !value.is_null() {
                        boolean(value, &format!("/stream_options/{key}"));
                    }
                }
            }
        }
    }
    if let Some(format) = map.get("response_format") {
        if !format.is_null() {
            validate_openai_response_format(format, "/response_format");
        }
    }
    if let Some(tools) = map.get("tools") {
        if !tools.is_null() {
            for (index, tool) in array(tools, "/tools").iter().enumerate() {
                validate_openai_tool(tool, &format!("/tools/{index}"));
            }
        }
    }
    if let Some(choice) = map.get("tool_choice") {
        if !choice.is_null() {
            validate_openai_tool_choice(choice, "/tool_choice");
        }
    }
    if let Some(cache) = map.get("prompt_cache_options") {
        if !cache.is_null() {
            let cache = object(cache, "/prompt_cache_options");
            keys(cache, &["mode", "ttl"], &[], "/prompt_cache_options");
            if let Some(mode) = cache.get("mode") {
                one_of(
                    mode,
                    &["implicit", "explicit"],
                    "/prompt_cache_options/mode",
                );
            }
            if let Some(ttl) = cache.get("ttl") {
                one_of(ttl, &["30m"], "/prompt_cache_options/ttl");
            }
        }
    }
    if let Some(parallel) = map.get("parallel_tool_calls") {
        boolean(parallel, "/parallel_tool_calls");
    }
    let messages = array(map.get("messages").unwrap(), "/messages");
    assert!(!messages.is_empty(), "/messages must not be empty");
    for (index, message) in messages.iter().enumerate() {
        validate_openai_message(message, &format!("/messages/{index}"));
    }
}

fn validate_openai_response_format(value: &Value, path: &str) {
    let map = object(value, path);
    let kind = one_of(
        map.get("type").expect("response_format type"),
        &["text", "json_object", "json_schema"],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "text" => keys(map, &["type"], &["type"], path),
        "json_object" => keys(map, &["type"], &["type"], path),
        _ => {
            keys(
                map,
                &["type", "json_schema"],
                &["type", "json_schema"],
                path,
            );
            let schema = object(&map["json_schema"], &format!("{path}/json_schema"));
            keys(
                schema,
                &["name", "description", "schema", "strict"],
                &["name", "schema"],
                &format!("{path}/json_schema"),
            );
            string(&schema["name"], &format!("{path}/json_schema/name"));
            object(&schema["schema"], &format!("{path}/json_schema/schema"));
            if let Some(strict) = schema.get("strict") {
                boolean(strict, &format!("{path}/json_schema/strict"));
            }
        }
    }
}

fn validate_openai_tool(value: &Value, path: &str) {
    let map = object(value, path);
    let kind = one_of(
        map.get("type").expect("tool type"),
        &["function", "custom"],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "function" => {
            keys(map, &["type", "function"], &["type", "function"], path);
            let function = object(&map["function"], &format!("{path}/function"));
            keys(
                function,
                &["name", "description", "parameters", "strict"],
                &["name"],
                &format!("{path}/function"),
            );
            string(&function["name"], &format!("{path}/function/name"));
            if let Some(parameters) = function.get("parameters") {
                if !parameters.is_null() {
                    object(parameters, &format!("{path}/function/parameters"));
                }
            }
            if let Some(strict) = function.get("strict") {
                boolean(strict, &format!("{path}/function/strict"));
            }
        }
        _ => {
            keys(map, &["type", "custom"], &["type", "custom"], path);
            let custom = object(&map["custom"], &format!("{path}/custom"));
            keys(
                custom,
                &["name", "description", "format"],
                &["name"],
                &format!("{path}/custom"),
            );
            string(&custom["name"], &format!("{path}/custom/name"));
        }
    }
}

fn validate_openai_tool_choice(value: &Value, path: &str) {
    if let Some(kind) = value.as_str() {
        assert!(
            ["none", "auto", "required"].contains(&kind),
            "{path}: unknown tool_choice {kind:?}"
        );
        return;
    }
    let map = object(value, path);
    let kind = one_of(
        map.get("type").expect("tool_choice type"),
        &["function", "custom", "allowed_tools"],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "function" => {
            keys(map, &["type", "function"], &["type", "function"], path);
            let function = object(&map["function"], &format!("{path}/function"));
            keys(function, &["name"], &["name"], &format!("{path}/function"));
            string(&function["name"], &format!("{path}/function/name"));
        }
        "custom" => {
            keys(map, &["type", "custom"], &["type", "custom"], path);
            let custom = object(&map["custom"], &format!("{path}/custom"));
            keys(custom, &["name"], &["name"], &format!("{path}/custom"));
        }
        _ => {
            keys(
                map,
                &["type", "allowed_tools"],
                &["type", "allowed_tools"],
                path,
            );
            let allowed = object(&map["allowed_tools"], &format!("{path}/allowed_tools"));
            keys(
                allowed,
                &["mode", "tools"],
                &["mode", "tools"],
                &format!("{path}/allowed_tools"),
            );
        }
    }
}

fn validate_openai_message(value: &Value, path: &str) {
    let map = object(value, path);
    let role = one_of(
        map.get("role").expect("message role"),
        &[
            "system",
            "developer",
            "user",
            "assistant",
            "tool",
            "function",
        ],
        &format!("{path}/role"),
    );
    match role.as_str() {
        "system" | "developer" => {
            keys(
                map,
                &["role", "content", "name"],
                &["role", "content"],
                path,
            );
            validate_openai_text_or_parts(&map["content"], &format!("{path}/content"));
            optional_string(map, "name", path);
        }
        "user" => {
            keys(
                map,
                &["role", "content", "name"],
                &["role", "content"],
                path,
            );
            match &map["content"] {
                // OpenAI permits empty user text; only the shape is validated.
                Value::String(_) => {}
                Value::Array(parts) => {
                    assert!(!parts.is_empty(), "{path}/content must not be empty");
                    for (index, part) in parts.iter().enumerate() {
                        let part_path = format!("{path}/content/{index}");
                        let part = object(part, &part_path);
                        let kind = one_of(
                            part.get("type").expect("part type"),
                            &["text", "image_url", "input_audio", "file"],
                            &format!("{part_path}/type"),
                        );
                        match kind.as_str() {
                            "text" => {
                                keys(
                                    part,
                                    &["type", "text", "prompt_cache_breakpoint"],
                                    &["type", "text"],
                                    &part_path,
                                );
                                string(&part["text"], &format!("{part_path}/text"));
                            }
                            "image_url" => {
                                keys(
                                    part,
                                    &["type", "image_url", "prompt_cache_breakpoint"],
                                    &["type", "image_url"],
                                    &part_path,
                                );
                                let image =
                                    object(&part["image_url"], &format!("{part_path}/image_url"));
                                keys(
                                    image,
                                    &["url", "detail"],
                                    &["url"],
                                    &format!("{part_path}/image_url"),
                                );
                                string(&image["url"], &format!("{part_path}/image_url/url"));
                                if let Some(detail) = image.get("detail") {
                                    one_of(
                                        detail,
                                        &["auto", "low", "high", "original"],
                                        &format!("{part_path}/image_url/detail"),
                                    );
                                }
                            }
                            "input_audio" => {
                                keys(
                                    part,
                                    &["type", "input_audio", "prompt_cache_breakpoint"],
                                    &["type", "input_audio"],
                                    &part_path,
                                );
                                let audio = object(
                                    &part["input_audio"],
                                    &format!("{part_path}/input_audio"),
                                );
                                keys(
                                    audio,
                                    &["data", "format"],
                                    &["data", "format"],
                                    &format!("{part_path}/input_audio"),
                                );
                                one_of(
                                    &audio["format"],
                                    &["wav", "mp3"],
                                    &format!("{part_path}/input_audio/format"),
                                );
                            }
                            _ => {
                                keys(
                                    part,
                                    &["type", "file", "prompt_cache_breakpoint"],
                                    &["type", "file"],
                                    &part_path,
                                );
                                let file = object(&part["file"], &format!("{part_path}/file"));
                                keys(
                                    file,
                                    &["file_id", "file_data", "filename"],
                                    &[],
                                    &format!("{part_path}/file"),
                                );
                            }
                        }
                        validate_openai_cache_breakpoint(part, &part_path);
                    }
                }
                other => panic!("{path}/content: unexpected value {other}"),
            }
        }
        "assistant" => {
            keys(
                map,
                &[
                    "role",
                    "content",
                    "name",
                    "refusal",
                    "tool_calls",
                    "function_call",
                    "audio",
                    "reasoning_content",
                    "reasoning",
                ],
                &["role"],
                path,
            );
            match &map["content"] {
                Value::String(_) | Value::Null => {}
                Value::Array(parts) => {
                    for (index, part) in parts.iter().enumerate() {
                        let part_path = format!("{path}/content/{index}");
                        let part = object(part, &part_path);
                        let kind = one_of(
                            part.get("type").expect("part type"),
                            &["text", "refusal"],
                            &format!("{part_path}/type"),
                        );
                        if kind == "text" {
                            keys(
                                part,
                                &["type", "text", "prompt_cache_breakpoint"],
                                &["type", "text"],
                                &part_path,
                            );
                            string(&part["text"], &format!("{part_path}/text"));
                        } else {
                            keys(part, &["type", "refusal"], &["type", "refusal"], &part_path);
                            string(&part["refusal"], &format!("{part_path}/refusal"));
                        }
                    }
                }
                other => panic!("{path}/content: unexpected value {other}"),
            }
            if let Some(calls) = map.get("tool_calls") {
                if !calls.is_null() {
                    for (index, call) in array(calls, &format!("{path}/tool_calls"))
                        .iter()
                        .enumerate()
                    {
                        let call_path = format!("{path}/tool_calls/{index}");
                        let call = object(call, &call_path);
                        keys(
                            call,
                            &["id", "type", "function", "custom"],
                            &["id", "type"],
                            &call_path,
                        );
                        string(&call["id"], &format!("{call_path}/id"));
                        let kind = one_of(
                            &call["type"],
                            &["function", "custom"],
                            &format!("{call_path}/type"),
                        );
                        if kind == "function" {
                            let function =
                                object(&call["function"], &format!("{call_path}/function"));
                            keys(
                                function,
                                &["name", "arguments"],
                                &["name", "arguments"],
                                &format!("{call_path}/function"),
                            );
                            string(&function["name"], &format!("{call_path}/function/name"));
                            string(
                                &function["arguments"],
                                &format!("{call_path}/function/arguments"),
                            );
                        } else {
                            let custom = object(&call["custom"], &format!("{call_path}/custom"));
                            keys(
                                custom,
                                &["name", "input"],
                                &["name", "input"],
                                &format!("{call_path}/custom"),
                            );
                            string(&custom["name"], &format!("{call_path}/custom/name"));
                            string(&custom["input"], &format!("{call_path}/custom/input"));
                        }
                    }
                }
            }
        }
        "tool" => {
            keys(
                map,
                &["role", "content", "tool_call_id"],
                &["role", "content", "tool_call_id"],
                path,
            );
            string(&map["tool_call_id"], &format!("{path}/tool_call_id"));
            match &map["content"] {
                Value::String(_) => {}
                Value::Array(parts) => {
                    for (index, part) in parts.iter().enumerate() {
                        let part_path = format!("{path}/content/{index}");
                        let part = object(part, &part_path);
                        keys(
                            part,
                            &["type", "text", "prompt_cache_breakpoint"],
                            &["type", "text"],
                            &part_path,
                        );
                        one_of(&part["type"], &["text"], &format!("{part_path}/type"));
                        string(&part["text"], &format!("{part_path}/text"));
                    }
                }
                other => panic!("{path}/content: unexpected value {other}"),
            }
        }
        _ => {
            keys(
                map,
                &["role", "name", "content"],
                &["role", "name", "content"],
                path,
            );
            string(&map["name"], &format!("{path}/name"));
            match &map["content"] {
                Value::String(_) | Value::Null => {}
                other => panic!("{path}/content: unexpected value {other}"),
            }
        }
    }
}

fn validate_openai_text_or_parts(value: &Value, path: &str) {
    match value {
        Value::String(text) => assert!(!text.is_empty(), "{path} must not be empty"),
        Value::Array(parts) => {
            assert!(!parts.is_empty(), "{path} must not be empty");
            for (index, part) in parts.iter().enumerate() {
                let part_path = format!("{path}/{index}");
                let part = object(part, &part_path);
                keys(
                    part,
                    &["type", "text", "prompt_cache_breakpoint"],
                    &["type", "text"],
                    &part_path,
                );
                one_of(&part["type"], &["text"], &format!("{part_path}/type"));
                string(&part["text"], &format!("{part_path}/text"));
                validate_openai_cache_breakpoint(part, &part_path);
            }
        }
        other => panic!("{path}: unexpected value {other}"),
    }
}

fn validate_openai_cache_breakpoint(part: &Map<String, Value>, path: &str) {
    if let Some(cache) = part.get("prompt_cache_breakpoint") {
        if !cache.is_null() {
            let cache = object(cache, &format!("{path}/prompt_cache_breakpoint"));
            keys(
                cache,
                &["mode", "ttl"],
                &["mode"],
                &format!("{path}/prompt_cache_breakpoint"),
            );
            one_of(
                &cache["mode"],
                &["explicit"],
                &format!("{path}/prompt_cache_breakpoint/mode"),
            );
            if let Some(ttl) = cache.get("ttl") {
                one_of(
                    ttl,
                    &["30m", "12h"],
                    &format!("{path}/prompt_cache_breakpoint/ttl"),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// OpenAI response validator + stream reference client
// ---------------------------------------------------------------------------

const OPENAI_FINISH_REASONS: &[&str] = &[
    "stop",
    "length",
    "tool_calls",
    "content_filter",
    "function_call",
];

fn validate_openai_usage(value: &Value, path: &str) {
    let map = object(value, path);
    keys(
        map,
        &[
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
            "prompt_tokens_details",
            "completion_tokens_details",
        ],
        &["prompt_tokens", "completion_tokens", "total_tokens"],
        path,
    );
    for key in ["prompt_tokens", "completion_tokens", "total_tokens"] {
        assert!(
            integer(&map[key], &format!("{path}/{key}")) >= 0,
            "{path}/{key} must be >= 0"
        );
    }
    if let Some(details) = map.get("prompt_tokens_details") {
        if !details.is_null() {
            let details = object(details, &format!("{path}/prompt_tokens_details"));
            keys(
                details,
                &[
                    "cached_tokens",
                    "cache_write_tokens",
                    "audio_tokens",
                    "text_tokens",
                    "image_tokens",
                ],
                &[],
                &format!("{path}/prompt_tokens_details"),
            );
            for (key, value) in details {
                assert!(
                    integer(value, key) >= 0,
                    "{path}/prompt_tokens_details/{key} must be >= 0"
                );
            }
        }
    }
    if let Some(details) = map.get("completion_tokens_details") {
        if !details.is_null() {
            let details = object(details, &format!("{path}/completion_tokens_details"));
            keys(
                details,
                &[
                    "reasoning_tokens",
                    "audio_tokens",
                    "accepted_prediction_tokens",
                    "rejected_prediction_tokens",
                    "text_tokens",
                ],
                &[],
                &format!("{path}/completion_tokens_details"),
            );
            for (key, value) in details {
                assert!(
                    integer(value, key) >= 0,
                    "{path}/completion_tokens_details/{key} must be >= 0"
                );
            }
        }
    }
}

pub fn validate_openai_completion(value: &Value) {
    let map = object(value, "");
    keys(
        map,
        &[
            "id",
            "object",
            "created",
            "model",
            "choices",
            "usage",
            "service_tier",
            "system_fingerprint",
            "metadata",
            "moderation",
        ],
        &["id", "object", "created", "model", "choices"],
        "",
    );
    string(&map["id"], "/id");
    one_of(&map["object"], &["chat.completion"], "/object");
    integer(&map["created"], "/created");
    string(&map["model"], "/model");
    if let Some(tier) = map.get("service_tier") {
        if !tier.is_null() {
            one_of(tier, OPENAI_SERVICE_TIERS, "/service_tier");
        }
    }
    if let Some(usage) = map.get("usage") {
        if !usage.is_null() {
            validate_openai_usage(usage, "/usage");
        }
    }
    let choices = array(&map["choices"], "/choices");
    assert!(!choices.is_empty(), "/choices must not be empty");
    for (index, choice) in choices.iter().enumerate() {
        let path = format!("/choices/{index}");
        let choice = object(choice, &path);
        keys(
            choice,
            &["index", "message", "finish_reason", "logprobs"],
            &["index", "message", "finish_reason"],
            &path,
        );
        integer(&choice["index"], &format!("{path}/index"));
        one_of(
            &choice["finish_reason"],
            OPENAI_FINISH_REASONS,
            &format!("{path}/finish_reason"),
        );
        let message = object(&choice["message"], &format!("{path}/message"));
        keys(
            message,
            &[
                "role",
                "content",
                "refusal",
                "tool_calls",
                "function_call",
                "annotations",
                "audio",
                "reasoning_content",
                "reasoning",
            ],
            &["role"],
            &format!("{path}/message"),
        );
        one_of(
            &message["role"],
            &["assistant"],
            &format!("{path}/message/role"),
        );
        if let Some(content) = message.get("content") {
            if !content.is_null() {
                string(content, &format!("{path}/message/content"));
            }
        }
        if let Some(refusal) = message.get("refusal") {
            if !refusal.is_null() {
                string(refusal, &format!("{path}/message/refusal"));
            }
        }
        if let Some(calls) = message.get("tool_calls") {
            if !calls.is_null() {
                let calls = array(calls, &format!("{path}/message/tool_calls"));
                for (call_index, call) in calls.iter().enumerate() {
                    let call_path = format!("{path}/message/tool_calls/{call_index}");
                    let call = object(call, &call_path);
                    keys(
                        call,
                        &["id", "type", "function"],
                        &["id", "type", "function"],
                        &call_path,
                    );
                    one_of(&call["type"], &["function"], &format!("{call_path}/type"));
                    let function = object(&call["function"], &format!("{call_path}/function"));
                    keys(
                        function,
                        &["name", "arguments"],
                        &["name", "arguments"],
                        &format!("{call_path}/function"),
                    );
                    let arguments = string(
                        &function["arguments"],
                        &format!("{call_path}/function/arguments"),
                    );
                    if !arguments.is_empty() {
                        serde_json::from_str::<Value>(arguments).unwrap_or_else(|error| {
                            panic!("{call_path}/function/arguments is not valid JSON: {error}")
                        });
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct OpenAiStream {
    pub chunks: Vec<Value>,
    pub done: bool,
    /// Accumulated `choices[0].message`, as a strict OpenAI client would build it.
    pub message: Value,
    pub finish_reason: Option<String>,
    pub usage: Option<Value>,
}

pub fn validate_openai_stream(text: &str) -> OpenAiStream {
    let frames = json_frames(text);
    let mut id: Option<String> = None;
    let mut model: Option<String> = None;
    let mut created: Option<i64> = None;
    let mut content = String::new();
    let mut reasoning: Option<String> = None;
    let mut refusal: Option<String> = None;
    let mut tool_calls: Vec<(u64, String, String, String)> = Vec::new(); // index,id,name,args
    let mut finish_reason = None;
    let mut usage = None;
    let mut chunks = Vec::new();
    let mut done = false;
    let mut finished = false;
    let mut saw_role = false;
    for (event, value) in frames {
        assert!(
            event.is_none(),
            "OpenAI stream frames must not carry an event name"
        );
        if value == Value::String("[DONE]".into()) {
            assert!(!done, "[DONE] must appear once");
            done = true;
            continue;
        }
        assert!(!done, "data after [DONE]");
        let map = object(&value, "chunk");
        keys(
            map,
            &[
                "id",
                "object",
                "created",
                "model",
                "choices",
                "usage",
                "service_tier",
                "system_fingerprint",
                "obfuscation",
                "moderation",
            ],
            &["id", "object", "created", "model", "choices"],
            "chunk",
        );
        one_of(&map["object"], &["chat.completion.chunk"], "chunk/object");
        let chunk_id = string(&map["id"], "chunk/id").to_owned();
        let chunk_model = string(&map["model"], "chunk/model").to_owned();
        let chunk_created = integer(&map["created"], "chunk/created");
        match (&id, &model, created) {
            (None, None, None) => {
                id = Some(chunk_id.clone());
                model = Some(chunk_model.clone());
                created = Some(chunk_created);
            }
            (Some(id), Some(model), Some(created)) => {
                assert_eq!(&chunk_id, id, "chunk id changed mid-stream");
                assert_eq!(&chunk_model, model, "chunk model changed mid-stream");
                assert_eq!(chunk_created, created, "chunk created changed mid-stream");
            }
            _ => unreachable!(),
        }
        if let Some(chunk_usage) = map.get("usage") {
            if !chunk_usage.is_null() {
                validate_openai_usage(chunk_usage, "chunk/usage");
                usage = Some(chunk_usage.clone());
            }
        }
        let choices = array(&map["choices"], "chunk/choices");
        assert!(choices.len() <= 1, "nazgul must emit at most one choice");
        if let Some(choice) = choices.first() {
            let choice = object(choice, "chunk/choices/0");
            keys(
                choice,
                &["index", "delta", "finish_reason", "logprobs"],
                &["index", "delta", "finish_reason"],
                "chunk/choices/0",
            );
            assert_eq!(integer(&choice["index"], "chunk/choices/0/index"), 0);
            if let Some(reason) = choice.get("finish_reason") {
                if !reason.is_null() {
                    one_of(
                        reason,
                        OPENAI_FINISH_REASONS,
                        "chunk/choices/0/finish_reason",
                    );
                    assert!(!finished, "finish_reason appeared twice");
                    finished = true;
                    finish_reason = Some(string(reason, "finish_reason").to_owned());
                }
            }
            let delta = object(&choice["delta"], "chunk/choices/0/delta");
            keys(
                delta,
                &[
                    "role",
                    "content",
                    "reasoning_content",
                    "reasoning",
                    "refusal",
                    "tool_calls",
                    "function_call",
                    "audio",
                ],
                &[],
                "chunk/choices/0/delta",
            );
            if let Some(role) = delta.get("role") {
                if !role.is_null() {
                    assert!(!saw_role, "role delta appeared twice");
                    saw_role = true;
                    one_of(role, &["assistant"], "chunk/delta/role");
                }
            }
            if let Some(text) = delta.get("content") {
                if !text.is_null() {
                    content.push_str(string(text, "chunk/delta/content"));
                }
            }
            for key in ["reasoning_content", "reasoning"] {
                if let Some(text) = delta.get(key) {
                    if !text.is_null() {
                        let text = string(text, &format!("chunk/delta/{key}"));
                        reasoning.get_or_insert_with(String::new).push_str(text);
                    }
                }
            }
            if let Some(value) = delta.get("refusal") {
                if !value.is_null() {
                    refusal
                        .get_or_insert_with(String::new)
                        .push_str(string(value, "chunk/delta/refusal"));
                }
            }
            if let Some(calls) = delta.get("tool_calls") {
                if !calls.is_null() {
                    for (position, call) in
                        array(calls, "chunk/delta/tool_calls").iter().enumerate()
                    {
                        let call = object(call, &format!("chunk/delta/tool_calls/{position}"));
                        keys(
                            call,
                            &["index", "id", "type", "function"],
                            &["index"],
                            &format!("chunk/delta/tool_calls/{position}"),
                        );
                        let call_index = integer(&call["index"], "tool_calls/index") as u64;
                        let slot = match tool_calls.iter().position(|call| call.0 == call_index) {
                            Some(slot) => slot,
                            None => {
                                assert!(
                                    call.get("id").and_then(Value::as_str).is_some(),
                                    "the first fragment of tool call {call_index} must carry an id"
                                );
                                tool_calls.push((
                                    call_index,
                                    String::new(),
                                    String::new(),
                                    String::new(),
                                ));
                                tool_calls.len() - 1
                            }
                        };
                        if let Some(id) = call.get("id") {
                            if !id.is_null() {
                                let id = string(id, "tool_calls/id");
                                assert!(
                                    tool_calls[slot].1.is_empty() || tool_calls[slot].1 == id,
                                    "tool call id changed mid-stream"
                                );
                                tool_calls[slot].1 = id.to_owned();
                            }
                        }
                        if let Some(kind) = call.get("type") {
                            if !kind.is_null() {
                                one_of(kind, &["function"], "tool_calls/type");
                            }
                        }
                        if let Some(function) = call.get("function") {
                            if !function.is_null() {
                                let function = object(function, "tool_calls/function");
                                keys(function, &["name", "arguments"], &[], "tool_calls/function");
                                if let Some(name) = function.get("name") {
                                    if !name.is_null() {
                                        tool_calls[slot].2 =
                                            string(name, "tool_calls/name").to_owned();
                                    }
                                }
                                if let Some(arguments) = function.get("arguments") {
                                    if !arguments.is_null() {
                                        tool_calls[slot]
                                            .3
                                            .push_str(string(arguments, "tool_calls/arguments"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        chunks.push(value);
    }
    assert!(done, "stream must end with data: [DONE]");
    assert!(!chunks.is_empty(), "stream must contain at least one chunk");
    let mut message = Map::new();
    message.insert("role".into(), Value::String("assistant".into()));
    message.insert(
        "content".into(),
        if content.is_empty() {
            Value::Null
        } else {
            Value::String(content)
        },
    );
    if let Some(reasoning) = reasoning {
        message.insert("reasoning_content".into(), Value::String(reasoning));
    }
    if let Some(refusal) = refusal {
        message.insert("refusal".into(), Value::String(refusal));
    }
    if !tool_calls.is_empty() {
        let mut calls: Vec<Value> = Vec::new();
        tool_calls.sort_by_key(|call| call.0);
        for (_, id, name, arguments) in tool_calls {
            calls.push(json!({
                "id": id,
                "type": "function",
                "function": {"name": name, "arguments": arguments}
            }));
        }
        message.insert("tool_calls".into(), Value::Array(calls));
    }
    OpenAiStream {
        chunks,
        done,
        message: Value::Object(message),
        finish_reason,
        usage,
    }
}

// ---------------------------------------------------------------------------
// Anthropic message validator + stream reference client
// ---------------------------------------------------------------------------

const ANTHROPIC_STOP_REASONS: &[&str] = &[
    "end_turn",
    "max_tokens",
    "stop_sequence",
    "tool_use",
    "pause_turn",
    "refusal",
    "model_context_window_exceeded",
];

const ANTHROPIC_MESSAGE_KEYS: &[&str] = &[
    "id",
    "type",
    "role",
    "model",
    "content",
    "stop_reason",
    "stop_sequence",
    "usage",
    "container",
    "diagnostics",
    "stop_details",
];

const ANTHROPIC_MESSAGE_REQUIRED: &[&str] = &[
    "id",
    "type",
    "role",
    "model",
    "content",
    "stop_reason",
    "stop_sequence",
    "usage",
];

fn validate_anthropic_usage(value: &Value, path: &str, delta: bool) {
    let map = object(value, path);
    let allowed: &[&str] = &[
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
        "cache_creation",
        "output_tokens_details",
        "server_tool_use",
        "service_tier",
        "inference_geo",
        "speed",
    ];
    let required: &[&str] = if delta {
        &["output_tokens"]
    } else {
        &["input_tokens", "output_tokens"]
    };
    keys(map, allowed, required, path);
    for key in [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ] {
        if let Some(value) = map.get(key) {
            if !value.is_null() {
                assert!(
                    integer(value, &format!("{path}/{key}")) >= 0,
                    "{path}/{key} must be >= 0"
                );
            }
        }
    }
    if let Some(tier) = map.get("service_tier") {
        if !tier.is_null() {
            one_of(
                tier,
                &["standard", "priority", "batch"],
                &format!("{path}/service_tier"),
            );
        }
    }
    if let Some(details) = map.get("output_tokens_details") {
        if !details.is_null() {
            let details = object(details, &format!("{path}/output_tokens_details"));
            keys(
                details,
                &["thinking_tokens"],
                &["thinking_tokens"],
                &format!("{path}/output_tokens_details"),
            );
            integer(&details["thinking_tokens"], "thinking_tokens");
        }
    }
    if let Some(creation) = map.get("cache_creation") {
        if !creation.is_null() {
            let creation = object(creation, &format!("{path}/cache_creation"));
            keys(
                creation,
                &["ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens"],
                &["ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens"],
                &format!("{path}/cache_creation"),
            );
        }
    }
    if let Some(tool_use) = map.get("server_tool_use") {
        if !tool_use.is_null() {
            let tool_use = object(tool_use, &format!("{path}/server_tool_use"));
            keys(
                tool_use,
                &["web_search_requests", "web_fetch_requests"],
                &["web_search_requests", "web_fetch_requests"],
                &format!("{path}/server_tool_use"),
            );
        }
    }
}

pub fn validate_anthropic_message(value: &Value) {
    let map = object(value, "");
    keys(map, ANTHROPIC_MESSAGE_KEYS, ANTHROPIC_MESSAGE_REQUIRED, "");
    string(&map["id"], "/id");
    one_of(&map["type"], &["message"], "/type");
    one_of(&map["role"], &["assistant"], "/role");
    string(&map["model"], "/model");
    assert!(
        !map["stop_reason"].is_null(),
        "/stop_reason must be non-null in a non-streaming response"
    );
    one_of(&map["stop_reason"], ANTHROPIC_STOP_REASONS, "/stop_reason");
    if let Some(sequence) = map.get("stop_sequence") {
        if !sequence.is_null() {
            string(sequence, "/stop_sequence");
        }
    }
    validate_anthropic_usage(&map["usage"], "/usage", false);
    let content = array(&map["content"], "/content");
    assert!(!content.is_empty(), "/content must not be empty");
    for (index, block) in content.iter().enumerate() {
        let path = format!("/content/{index}");
        validate_anthropic_block(block, &path);
        let kind = string(&block["type"], "type");
        assert!(
            ANTHROPIC_ASSISTANT_BLOCK_TYPES.contains(&kind),
            "{path}: block type {kind:?} is not valid in an assistant message"
        );
    }
}

#[derive(Debug)]
pub struct AnthropicStream {
    pub message: Value,
}

/// Strict reference client for the Anthropic raw SSE stream: validates the
/// event grammar and accumulates the final message.
pub fn validate_anthropic_stream(text: &str) -> AnthropicStream {
    let frames = parse_sse(text);
    let mut message: Option<Value> = None;
    let mut blocks: Vec<Value> = Vec::new();
    let mut open: Option<usize> = None;
    let mut stop_reason: Option<Value> = None;
    let mut stop_sequence: Option<Value> = None;
    let mut delta_usage: Option<Value> = None;
    let mut stopped = false;
    let mut started = false;
    for frame in frames {
        let data: Value = serde_json::from_str(&frame.data)
            .unwrap_or_else(|error| panic!("event data is not JSON: {error}: {:?}", frame.data));
        let data_map = object(&data, "event");
        let kind = string(data_map.get("type").expect("event type"), "event/type");
        assert_eq!(
            frame.event.as_deref(),
            Some(kind),
            "SSE event name must equal the JSON type"
        );
        assert!(!stopped, "events after message_stop / error");
        match kind {
            "message_start" => {
                assert!(!started, "message_start must be the first event");
                started = true;
                let start = object(
                    data_map.get("message").expect("message"),
                    "message_start/message",
                );
                keys(
                    start,
                    ANTHROPIC_MESSAGE_KEYS,
                    ANTHROPIC_MESSAGE_REQUIRED,
                    "message_start/message",
                );
                assert_eq!(
                    integer_or_len(start.get("content").unwrap(), "content"),
                    0,
                    "message_start content must be empty"
                );
                assert!(
                    start["stop_reason"].is_null(),
                    "message_start stop_reason must be null"
                );
                validate_anthropic_usage(&start["usage"], "message_start/message/usage", false);
                message = Some(data_map["message"].clone());
            }
            "content_block_start" => {
                assert!(started, "content_block_start before message_start");
                assert!(open.is_none(), "content_block_start inside an open block");
                let index = integer(
                    data_map.get("index").expect("index"),
                    "content_block_start/index",
                );
                assert_eq!(
                    index as usize,
                    blocks.len(),
                    "content block indexes must be contiguous"
                );
                let block = data_map
                    .get("content_block")
                    .expect("content_block")
                    .clone();
                validate_anthropic_block(&block, &format!("/content/{index}"));
                blocks.push(block);
                open = Some(index as usize);
            }
            "content_block_delta" => {
                assert!(started, "content_block_delta before message_start");
                let index = integer(
                    data_map.get("index").expect("index"),
                    "content_block_delta/index",
                ) as usize;
                assert_eq!(Some(index), open, "delta for a block that is not open");
                let delta = object(data_map.get("delta").expect("delta"), "delta");
                let delta_kind = one_of(
                    delta.get("type").expect("delta type"),
                    &[
                        "text_delta",
                        "input_json_delta",
                        "thinking_delta",
                        "signature_delta",
                        "citations_delta",
                    ],
                    "delta/type",
                );
                let block = &mut blocks[index];
                let block_kind = block["type"].as_str().unwrap().to_owned();
                match delta_kind.as_str() {
                    "text_delta" => {
                        assert_eq!(block_kind, "text", "text_delta on a {block_kind} block");
                        let text = string(delta.get("text").expect("text"), "delta/text");
                        let existing = block["text"].as_str().unwrap_or("").to_owned();
                        block["text"] = Value::String(existing + text);
                    }
                    "thinking_delta" => {
                        assert_eq!(
                            block_kind, "thinking",
                            "thinking_delta on a {block_kind} block"
                        );
                        let text =
                            string(delta.get("thinking").expect("thinking"), "delta/thinking");
                        let existing = block["thinking"].as_str().unwrap_or("").to_owned();
                        block["thinking"] = Value::String(existing + text);
                    }
                    "signature_delta" => {
                        assert_eq!(
                            block_kind, "thinking",
                            "signature_delta on a {block_kind} block"
                        );
                        let signature = string(
                            delta.get("signature").expect("signature"),
                            "delta/signature",
                        );
                        block["signature"] = Value::String(signature.to_owned());
                    }
                    "input_json_delta" => {
                        assert_eq!(
                            block_kind, "tool_use",
                            "input_json_delta on a {block_kind} block"
                        );
                        let partial = string(
                            delta.get("partial_json").expect("partial_json"),
                            "delta/partial_json",
                        );
                        block["_partial_json"] = Value::String(
                            block["_partial_json"].as_str().unwrap_or("").to_owned() + partial,
                        );
                    }
                    _ => {
                        assert_eq!(
                            block_kind, "text",
                            "citations_delta on a {block_kind} block"
                        );
                        let citation = delta
                            .get("citation")
                            .expect("citations_delta must carry `citation`");
                        object(citation, "delta/citation");
                    }
                }
            }
            "content_block_stop" => {
                assert!(started, "content_block_stop before message_start");
                let index = integer(
                    data_map.get("index").expect("index"),
                    "content_block_stop/index",
                ) as usize;
                assert_eq!(
                    Some(index),
                    open,
                    "content_block_stop for a block that is not open"
                );
                let block = &mut blocks[index];
                if block["type"] == "tool_use" {
                    let partial = block["_partial_json"].as_str().unwrap_or("").to_owned();
                    let input = if partial.trim().is_empty() {
                        Value::Object(Map::new())
                    } else {
                        serde_json::from_str(&partial).unwrap_or_else(|error| {
                            panic!("tool_use input_json_delta does not form valid JSON: {error}: {partial:?}")
                        })
                    };
                    object(&input, "tool_use/input");
                    block["input"] = input;
                    block.as_object_mut().unwrap().remove("_partial_json");
                }
                open = None;
            }
            "ping" => {
                keys(data_map, &["type"], &["type"], "ping");
            }
            "message_delta" => {
                assert!(started, "message_delta before message_start");
                assert!(open.is_none(), "message_delta inside an open block");
                let delta = object(data_map.get("delta").expect("delta"), "message_delta/delta");
                keys(
                    delta,
                    &["stop_reason", "stop_sequence", "stop_details", "container"],
                    &["stop_reason", "stop_sequence"],
                    "message_delta/delta",
                );
                if !delta["stop_reason"].is_null() {
                    one_of(
                        &delta["stop_reason"],
                        ANTHROPIC_STOP_REASONS,
                        "message_delta/delta/stop_reason",
                    );
                }
                if !delta["stop_sequence"].is_null() {
                    string(&delta["stop_sequence"], "message_delta/delta/stop_sequence");
                }
                stop_reason = Some(delta["stop_reason"].clone());
                stop_sequence = Some(delta["stop_sequence"].clone());
                let usage = data_map.get("usage").expect("message_delta/usage");
                validate_anthropic_usage(usage, "message_delta/usage", true);
                delta_usage = Some(usage.clone());
            }
            "message_stop" => {
                assert!(started, "message_stop before message_start");
                assert!(message.is_some(), "message_stop before message_start");
                keys(data_map, &["type"], &["type"], "message_stop");
                stopped = true;
            }
            "error" => {
                let error = object(data_map.get("error").expect("error"), "error/error");
                keys(
                    error,
                    &["type", "message"],
                    &["type", "message"],
                    "error/error",
                );
                stopped = true;
            }
            other => panic!("unknown Anthropic stream event type {other:?}"),
        }
    }
    assert!(started, "stream must start with message_start");
    assert!(stopped, "stream must end with message_stop");
    let mut message = message.expect("message");
    let mut start_usage = message["usage"].clone();
    if let (Some(usage), Some(delta)) = (
        start_usage.as_object_mut(),
        delta_usage.as_ref().and_then(Value::as_object),
    ) {
        for (key, value) in delta {
            usage.insert(key.clone(), value.clone());
        }
    }
    message["usage"] = start_usage;
    message["content"] = Value::Array(blocks);
    message["stop_reason"] = stop_reason.unwrap_or(Value::Null);
    message["stop_sequence"] = stop_sequence.unwrap_or(Value::Null);
    AnthropicStream { message }
}

fn integer_or_len(value: &Value, path: &str) -> usize {
    match value {
        Value::Array(items) => items.len(),
        other => integer(other, path) as usize,
    }
}

// ---------------------------------------------------------------------------
// Reference stream builders (spec-shaped source streams for tests)
// ---------------------------------------------------------------------------

/// Derive a valid Anthropic raw SSE stream from a non-streaming message object.
pub fn anthropic_stream_for_message(message: &Value) -> String {
    let map = object(message, "message");
    let mut out = String::new();
    let mut start = map.clone();
    start.insert("content".into(), Value::Array(Vec::new()));
    start.insert("stop_reason".into(), Value::Null);
    start.insert("stop_sequence".into(), Value::Null);
    out.push_str(&event_frame(
        "message_start",
        &json!({"type": "message_start", "message": Value::Object(start)}),
    ));
    out.push_str(&event_frame("ping", &json!({"type": "ping"})));
    for (index, block) in array(&map["content"], "content").iter().enumerate() {
        let mut block = object(block, "block").clone();
        let kind = block["type"].as_str().expect("block type").to_owned();
        match kind.as_str() {
            "text" => {
                let text = block["text"].as_str().unwrap_or("").to_owned();
                block.insert("text".into(), Value::String(String::new()));
                out.push_str(&event_frame("content_block_start", &json!({"type": "content_block_start", "index": index, "content_block": Value::Object(block)})));
                if !text.is_empty() {
                    out.push_str(&event_frame("content_block_delta", &json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": text}})));
                }
            }
            "thinking" => {
                let thinking = block["thinking"].as_str().unwrap_or("").to_owned();
                let signature = block["signature"].as_str().unwrap_or("").to_owned();
                block.insert("thinking".into(), Value::String(String::new()));
                block.insert("signature".into(), Value::String(String::new()));
                out.push_str(&event_frame("content_block_start", &json!({"type": "content_block_start", "index": index, "content_block": Value::Object(block)})));
                if !thinking.is_empty() {
                    out.push_str(&event_frame("content_block_delta", &json!({"type": "content_block_delta", "index": index, "delta": {"type": "thinking_delta", "thinking": thinking}})));
                }
                out.push_str(&event_frame("content_block_delta", &json!({"type": "content_block_delta", "index": index, "delta": {"type": "signature_delta", "signature": signature}})));
            }
            "tool_use" => {
                let input = block.remove("input").unwrap_or_else(|| json!({}));
                block.insert("input".into(), json!({}));
                out.push_str(&event_frame("content_block_start", &json!({"type": "content_block_start", "index": index, "content_block": Value::Object(block)})));
                let partial = serde_json::to_string(&input).unwrap_or_default();
                if !partial.is_empty() {
                    out.push_str(&event_frame("content_block_delta", &json!({"type": "content_block_delta", "index": index, "delta": {"type": "input_json_delta", "partial_json": partial}})));
                }
            }
            _ => {
                out.push_str(&event_frame("content_block_start", &json!({"type": "content_block_start", "index": index, "content_block": Value::Object(block)})));
            }
        }
        out.push_str(&event_frame(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": index}),
        ));
    }
    let usage = map
        .get("usage")
        .cloned()
        .unwrap_or_else(|| json!({"output_tokens": 0}));
    out.push_str(&event_frame(
        "message_delta",
        &json!({
            "type": "message_delta",
            "delta": {"stop_reason": map["stop_reason"], "stop_sequence": map["stop_sequence"]},
            "usage": usage,
        }),
    ));
    out.push_str(&event_frame(
        "message_stop",
        &json!({"type": "message_stop"}),
    ));
    out
}

/// Derive a valid OpenAI chat.completion.chunk stream from a non-streaming
/// completion object. Arguments and text are split into two fragments.
pub fn openai_stream_for_completion(completion: &Value) -> String {
    let map = object(completion, "completion");
    let id = map["id"].as_str().expect("id");
    let model = map["model"].as_str().expect("model");
    let created = map["created"].as_i64().unwrap_or(0);
    let choice = &map["choices"][0];
    let message = &choice["message"];
    let finish = choice["finish_reason"].clone();
    let usage = map.get("usage").cloned().unwrap_or(Value::Null);
    let base = |delta: Value, finish: Value| {
        json!({
            "id": id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}],
            "usage": null
        })
    };
    let mut chunks = Vec::new();
    chunks.push(base(
        json!({"role": "assistant", "content": ""}),
        Value::Null,
    ));
    if let Some(reasoning) = message.get("reasoning_content").and_then(Value::as_str) {
        chunks.push(base(json!({"reasoning_content": reasoning}), Value::Null));
    }
    if let Some(content) = message.get("content").and_then(Value::as_str) {
        if !content.is_empty() {
            let (first, second) = split_halves(content);
            chunks.push(base(json!({"content": first}), Value::Null));
            chunks.push(base(json!({"content": second}), Value::Null));
        }
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in calls.iter().enumerate() {
            let name = call["function"]["name"].as_str().unwrap_or("");
            let arguments = call["function"]["arguments"].as_str().unwrap_or("");
            chunks.push(base(
                json!({"tool_calls": [{"index": index, "id": call["id"], "type": "function", "function": {"name": name, "arguments": ""}}]}),
                Value::Null,
            ));
            if !arguments.is_empty() {
                let (first, second) = split_halves(arguments);
                chunks.push(base(
                    json!({"tool_calls": [{"index": index, "function": {"arguments": first}}]}),
                    Value::Null,
                ));
                chunks.push(base(
                    json!({"tool_calls": [{"index": index, "function": {"arguments": second}}]}),
                    Value::Null,
                ));
            }
        }
    }
    let mut final_chunk = base(json!({}), finish);
    final_chunk["usage"] = usage;
    chunks.push(final_chunk);
    let mut out = String::new();
    for chunk in chunks {
        out.push_str(&data_frame(&chunk));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

// ---------------------------------------------------------------------------
// Error body validation + fixtures
// ---------------------------------------------------------------------------

pub fn openai_error(kind: &str, message: &str, extra: Value) -> Value {
    let mut error = json!({"type": kind, "message": message, "param": null, "code": null});
    if let Value::Object(extra) = extra {
        for (key, field) in extra {
            error[key] = field;
        }
    }
    json!({"error": error})
}

pub fn anthropic_error(kind: &str, message: &str, extra: Value) -> Value {
    let mut value = json!({"type": "error", "error": {"type": kind, "message": message}});
    if let Value::Object(extra) = extra {
        for (key, field) in extra {
            value[key] = field;
        }
    }
    value
}

pub fn validate_anthropic_error(value: &Value) {
    let map = object(value, "");
    keys(map, &["type", "error"], &["type", "error"], "");
    one_of(&map["type"], &["error"], "/type");
    let error = object(&map["error"], "/error");
    keys(error, &["type", "message"], &["type", "message"], "/error");
    one_of(
        &error["type"],
        &[
            "invalid_request_error",
            "authentication_error",
            "permission_error",
            "not_found_error",
            "rate_limit_error",
            "api_error",
            "overloaded_error",
            "billing_error",
            "timeout_error",
            "request_too_large",
        ],
        "/error/type",
    );
    string(&error["message"], "/error/message");
}

pub fn validate_openai_error(value: &Value) {
    let map = object(value, "");
    keys(map, &["error"], &["error"], "");
    let error = object(&map["error"], "/error");
    keys(
        error,
        &["type", "message", "param", "code"],
        &["type", "message", "param", "code"],
        "/error",
    );
    string(&error["type"], "/error/type");
    string(&error["message"], "/error/message");
    assert!(error["param"].is_null() || error["param"].is_string());
    assert!(error["code"].is_null() || error["code"].is_string());
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn split_halves(text: &str) -> (&str, &str) {
    let mut boundary = text.len() / 2;
    while !text.is_char_boundary(boundary) {
        boundary += 1;
    }
    (&text[..boundary], &text[boundary..])
}

fn merge_extra(map: &mut Map<String, Value>, extra: Value) {
    if let Value::Object(extra) = extra {
        map.extend(extra);
    }
}

pub fn openai_request(messages: Value, extra: Value) -> Value {
    let mut map = Map::new();
    map.insert("model".into(), Value::String("gpt-x".into()));
    map.insert("messages".into(), messages);
    merge_extra(&mut map, extra);
    Value::Object(map)
}

pub fn anthropic_request(messages: Value, extra: Value) -> Value {
    let mut map = Map::new();
    map.insert("model".into(), Value::String("claude-x".into()));
    map.insert("max_tokens".into(), json!(1024));
    map.insert("messages".into(), messages);
    merge_extra(&mut map, extra);
    Value::Object(map)
}

pub fn openai_completion(message: Value, finish: &str, extra: Value) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String("chatcmpl-1".into()));
    map.insert("object".into(), Value::String("chat.completion".into()));
    map.insert("created".into(), json!(1_700_000_000));
    map.insert("model".into(), Value::String("gpt-x".into()));
    map.insert(
        "choices".into(),
        json!([{"index": 0, "message": message, "logprobs": null, "finish_reason": finish}]),
    );
    map.insert(
        "usage".into(),
        json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
    );
    merge_extra(&mut map, extra);
    Value::Object(map)
}

pub fn anthropic_message(content: Value, stop: &str, extra: Value) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String("msg_1".into()));
    map.insert("type".into(), Value::String("message".into()));
    map.insert("role".into(), Value::String("assistant".into()));
    map.insert("model".into(), Value::String("claude-x".into()));
    map.insert("content".into(), content);
    map.insert("stop_reason".into(), Value::String(stop.into()));
    map.insert("stop_sequence".into(), Value::Null);
    map.insert(
        "usage".into(),
        json!({
            "input_tokens": 10,
            "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 0,
            "output_tokens": 5,
            "service_tier": "standard"
        }),
    );
    merge_extra(&mut map, extra);
    Value::Object(map)
}

// ---------------------------------------------------------------------------
// Cross-message tool pairing rules
// ---------------------------------------------------------------------------

/// Every Anthropic `tool_use` block must be answered by a `tool_result` block
/// with the same id in the immediately following message, and every
/// `tool_result` must reference a `tool_use` from the immediately preceding
/// message (Anthropic Messages protocol). DeepSeek's Anthropic endpoint
/// enforces the same rule.
pub fn assert_anthropic_tool_pairing(request: &Value) {
    let messages = array(&request["messages"], "/messages");
    for (index, message) in messages.iter().enumerate() {
        let role = string(&message["role"], "role");
        let blocks = match &message["content"] {
            Value::Array(blocks) => blocks.as_slice(),
            _ => continue,
        };
        let tool_uses: Vec<&str> = blocks
            .iter()
            .filter(|block| block["type"] == "tool_use")
            .map(|block| string(&block["id"], "tool_use/id"))
            .collect();
        let tool_results: Vec<&str> = blocks
            .iter()
            .filter(|block| block["type"] == "tool_result")
            .map(|block| string(&block["tool_use_id"], "tool_result/tool_use_id"))
            .collect();
        if role == "assistant" && !tool_uses.is_empty() {
            let next = messages.get(index + 1).unwrap_or_else(|| {
                panic!("/messages/{index}: tool_use is not followed by a message")
            });
            assert_eq!(
                string(&next["role"], "role"),
                "user",
                "/messages/{index}: tool_use must be followed by a user message"
            );
            let next_blocks = match &next["content"] {
                Value::Array(blocks) => blocks.as_slice(),
                _ => panic!("/messages/{}: expected an array", index + 1),
            };
            let next_results: Vec<&str> = next_blocks
                .iter()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| string(&block["tool_use_id"], "tool_result/tool_use_id"))
                .collect();
            for id in &tool_uses {
                assert!(
                    next_results.contains(id),
                    "/messages/{index}: tool_use {id:?} has no tool_result in the next message"
                );
            }
        }
        for id in &tool_results {
            let previous = index
                .checked_sub(1)
                .and_then(|previous| messages.get(previous))
                .unwrap_or_else(|| {
                    panic!("/messages/{index}: tool_result without a preceding message")
                });
            let previous_blocks = match &previous["content"] {
                Value::Array(blocks) => blocks.as_slice(),
                _ => &[],
            };
            assert!(
                previous_blocks
                    .iter()
                    .any(|block| block["type"] == "tool_use" && block["id"] == *id),
                "/messages/{index}: tool_result {id:?} has no tool_use in the preceding message"
            );
        }
    }
}

/// Every OpenAI assistant message carrying `tool_calls` must be followed by one
/// `tool` message per call id, before any other role (OpenAI Chat Completions
/// protocol; DeepSeek enforces the same rule).
pub fn assert_openai_tool_pairing(request: &Value) {
    let messages = array(&request["messages"], "/messages");
    let mut index = 0;
    while index < messages.len() {
        let message = &messages[index];
        let role = string(&message["role"], "role");
        assert_ne!(
            role, "tool",
            "/messages/{index}: tool message without a preceding assistant tool_calls"
        );
        if role == "assistant"
            && let Some(calls) = message.get("tool_calls").and_then(Value::as_array)
            && !calls.is_empty()
        {
            let ids: Vec<&str> = calls
                .iter()
                .map(|call| string(&call["id"], "tool_call/id"))
                .collect();
            let mut seen = Vec::new();
            while let Some(next) = messages.get(index + 1) {
                if string(&next["role"], "role") != "tool" {
                    break;
                }
                let id = string(&next["tool_call_id"], "tool/tool_call_id");
                assert!(
                    ids.contains(&id),
                    "/messages/{}: tool message for unknown id {id:?}",
                    index + 1
                );
                assert!(
                    !seen.contains(&id),
                    "/messages/{}: duplicate tool message for {id:?}",
                    index + 1
                );
                seen.push(id);
                index += 1;
            }
            for id in &ids {
                assert!(
                    seen.contains(id),
                    "/messages/{index}: assistant tool call {id:?} has no tool message"
                );
            }
        }
        index += 1;
    }
}
