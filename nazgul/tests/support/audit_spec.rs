//! Independent validators used by the spec-conformance tests.
//!
//! These helpers encode the *official* OpenAI Chat Completions and Anthropic
//! Messages wire shapes. They deliberately do not reuse the shared support
//! layer and do not derive expectations from the crate under test.

#![allow(dead_code)]

use serde_json::{Map, Value};

pub fn object<'a>(value: &'a Value, what: &str) -> &'a Map<String, Value> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("{what}: expected object, got {}", kind(value)))
}

pub fn array<'a>(value: &'a Value, what: &str) -> &'a Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("{what}: expected array, got {}", kind(value)))
}

pub fn string<'a>(value: &'a Value, what: &str) -> &'a str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{what}: expected string, got {}", kind(value)))
}

pub fn number(value: &Value, what: &str) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("{what}: expected number, got {}", kind(value)))
}

pub fn boolean(value: &Value, what: &str) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| panic!("{what}: expected boolean, got {}", kind(value)))
}

pub fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn field<'a>(value: &'a Value, name: &str) -> &'a Value {
    object(value, name)
        .get(name)
        .unwrap_or_else(|| panic!("missing field `{name}` in {}", compact(value)))
}

pub fn optional<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    object(value, name)
        .get(name)
        .filter(|value| !value.is_null())
}

pub fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub fn tool_use_ids(message: &Value) -> Vec<String> {
    let Some(content) = optional(message, "content") else {
        return Vec::new();
    };
    let Value::Array(blocks) = content else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|block| block.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

pub fn tool_result_ids(message: &Value) -> Vec<String> {
    let Some(content) = optional(message, "content") else {
        return Vec::new();
    };
    let Value::Array(blocks) = content else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
        .filter_map(|block| {
            block
                .get("tool_use_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn validate_cache_control(value: &Value, what: &str) {
    let map = object(value, what);
    assert_eq!(
        map.get("type").and_then(Value::as_str),
        Some("ephemeral"),
        "{what}: cache_control.type"
    );
    if let Some(ttl) = map.get("ttl") {
        let ttl = string(ttl, what);
        assert!(
            matches!(ttl, "5m" | "1h"),
            "{what}: cache_control.ttl `{ttl}` is not in the Anthropic enum"
        );
    }
}

fn validate_anthropic_image_source(value: &Value, what: &str) {
    let map = object(value, what);
    match string(field(value, "type"), what) {
        "base64" => {
            let media = string(field(value, "media_type"), what);
            assert!(
                matches!(
                    media,
                    "image/jpeg" | "image/png" | "image/gif" | "image/webp"
                ),
                "{what}: invalid image media_type `{media}`"
            );
            string(field(value, "data"), what);
        }
        "url" => {
            string(field(value, "url"), what);
        }
        "file" => {
            string(field(value, "file_id"), what);
        }
        other => panic!("{what}: invalid image source type `{other}`"),
    }
    assert!(map.contains_key("type"));
}

fn validate_anthropic_document_source(value: &Value, what: &str) {
    object(value, what);
    match string(field(value, "type"), what) {
        "base64" => {
            assert_eq!(
                string(field(value, "media_type"), what),
                "application/pdf",
                "{what}: Anthropic base64 document media_type"
            );
            string(field(value, "data"), what);
        }
        "text" => {
            assert_eq!(
                string(field(value, "media_type"), what),
                "text/plain",
                "{what}: Anthropic plain-text document media_type"
            );
            string(field(value, "data"), what);
        }
        "content" => match field(value, "content") {
            Value::String(_) => {}
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let at = format!("{what}/content/{index}");
                    let block_type = string(field(item, "type"), &at);
                    assert!(
                        matches!(block_type, "text" | "image"),
                        "{at}: only text/image blocks are valid in a content document source"
                    );
                    validate_anthropic_block(item, &at, "user");
                }
            }
            other => panic!(
                "{what}: content must be string or array, got {}",
                kind(other)
            ),
        },
        "url" => {
            string(field(value, "url"), what);
        }
        "file" => {
            string(field(value, "file_id"), what);
        }
        other => panic!("{what}: invalid document source type `{other}`"),
    }
}

/// Validate one Anthropic `ContentBlockParam`/`ContentBlock`.
pub fn validate_anthropic_block(value: &Value, what: &str, role: &str) {
    object(value, what);
    let block_type = string(field(value, "type"), what);
    match block_type {
        "text" => {
            let text = string(field(value, "text"), what);
            if role != "assistant_response" {
                assert!(!text.is_empty(), "{what}: TextBlockParam.text minLength 1");
            }
            if let Some(cache) = optional(value, "cache_control") {
                validate_cache_control(cache, what);
            }
            if let Some(citations) = optional(value, "citations") {
                array(citations, what);
            }
        }
        "image" => {
            assert_eq!(role, "user", "{what}: image blocks are user-only");
            validate_anthropic_image_source(field(value, "source"), what);
            if let Some(cache) = optional(value, "cache_control") {
                validate_cache_control(cache, what);
            }
        }
        "document" => {
            assert_eq!(role, "user", "{what}: document blocks are user-only");
            validate_anthropic_document_source(field(value, "source"), what);
            if let Some(cache) = optional(value, "cache_control") {
                validate_cache_control(cache, what);
            }
            if let Some(title) = optional(value, "title") {
                string(title, what);
            }
            if let Some(context) = optional(value, "context") {
                string(context, what);
            }
        }
        "tool_use" => {
            assert!(
                matches!(role, "assistant" | "assistant_response"),
                "{what}: tool_use is assistant-only"
            );
            let id = string(field(value, "id"), what);
            assert!(
                !id.is_empty()
                    && id
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
                "{what}: tool_use.id `{id}` violates ^[a-zA-Z0-9_-]+$"
            );
            let name = string(field(value, "name"), what);
            assert!(!name.is_empty(), "{what}: tool_use.name minLength 1");
            object(field(value, "input"), what);
            if let Some(cache) = optional(value, "cache_control") {
                validate_cache_control(cache, what);
            }
        }
        "tool_result" => {
            assert_eq!(role, "user", "{what}: tool_result is user-only");
            let id = string(field(value, "tool_use_id"), what);
            assert!(
                !id.is_empty()
                    && id
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
                "{what}: tool_result.tool_use_id `{id}` violates ^[a-zA-Z0-9_-]+$"
            );
            match optional(value, "content") {
                None => {}
                Some(Value::String(_)) => {}
                Some(Value::Array(items)) => {
                    for (index, item) in items.iter().enumerate() {
                        validate_anthropic_block(item, &format!("{what}/content/{index}"), "user");
                    }
                }
                Some(other) => panic!(
                    "{what}: tool_result.content must be string or array, got {}",
                    kind(other)
                ),
            }
            if let Some(cache) = optional(value, "cache_control") {
                validate_cache_control(cache, what);
            }
        }
        "thinking" => {
            assert!(
                matches!(role, "assistant" | "assistant_response"),
                "{what}: thinking is assistant-only"
            );
            string(field(value, "thinking"), what);
            string(field(value, "signature"), what);
        }
        "redacted_thinking" => {
            assert!(
                matches!(role, "assistant" | "assistant_response"),
                "{what}: redacted_thinking is assistant-only"
            );
            string(field(value, "data"), what);
        }
        "server_tool_use" => {
            assert!(
                matches!(role, "assistant" | "assistant_response"),
                "{what}: server_tool_use is assistant-only"
            );
            string(field(value, "id"), what);
            string(field(value, "name"), what);
            object(field(value, "input"), what);
        }
        other if role == "assistant_response" => {
            // Anthropic response content includes server tool result blocks.
            assert!(
                matches!(
                    other,
                    "web_search_tool_result"
                        | "web_fetch_tool_result"
                        | "code_execution_tool_result"
                        | "bash_code_execution_tool_result"
                        | "text_editor_code_execution_tool_result"
                        | "tool_search_tool_result"
                        | "container_upload"
                        | "search_result"
                ),
                "{what}: unknown Anthropic response block type `{other}`"
            );
        }
        other => panic!("{what}: unknown Anthropic request block type `{other}`"),
    }
}

/// Validate an Anthropic `POST /v1/messages` request body.
pub fn validate_anthropic_request(value: &Value) {
    object(value, "anthropic request");
    string(field(value, "model"), "anthropic request.model");
    let max_tokens = number(field(value, "max_tokens"), "anthropic request.max_tokens");
    assert!(max_tokens >= 0.0, "max_tokens must be >= 0");
    assert!(max_tokens.fract() == 0.0, "max_tokens must be an integer");

    if let Some(system) = optional(value, "system") {
        match system {
            Value::String(_) => {}
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let at = format!("system/{index}");
                    assert_eq!(
                        string(field(item, "type"), &at),
                        "text",
                        "{at}: only text blocks are valid in system"
                    );
                    validate_anthropic_block(item, &at, "user");
                }
            }
            other => panic!("system must be string or array, got {}", kind(other)),
        }
    }

    let messages = array(field(value, "messages"), "messages");
    assert!(!messages.is_empty(), "messages minItems 1");

    if let Some(tools) = optional(value, "tools") {
        for (index, tool) in array(tools, "tools").iter().enumerate() {
            let at = format!("tools/{index}");
            object(tool, &at);
            // Server tool unions carry a `type` other than `custom`; their
            // concrete shape is tool-specific and not validated here.
            let tool_type = optional(tool, "type").and_then(Value::as_str);
            if tool_type.is_none() || tool_type == Some("custom") {
                let name = string(field(tool, "name"), &at);
                assert!(!name.is_empty(), "{at}: tool.name minLength 1");
                object(field(tool, "input_schema"), &at);
            }
        }
    }

    // Tool results must answer a tool_use from the immediately preceding
    // assistant turn; tool_use blocks from that turn must all be answered by
    // the next user turn.
    let mut pending_tool_uses: Vec<String> = Vec::new();
    let mut previous_role = String::new();
    for (index, message) in messages.iter().enumerate() {
        let at = format!("messages/{index}");
        let role = string(field(message, "role"), &at);
        assert!(
            matches!(role, "user" | "assistant" | "system"),
            "{at}: invalid role `{role}`"
        );
        let content = field(message, "content");
        match content {
            Value::String(_) => {}
            Value::Array(blocks) => {
                for (block_index, block) in blocks.iter().enumerate() {
                    validate_anthropic_block(block, &format!("{at}/content/{block_index}"), role);
                }
            }
            other => panic!("{at}.content must be string or array, got {}", kind(other)),
        }
        if role == "user" {
            let results = tool_result_ids(message);
            for id in &results {
                assert!(
                    pending_tool_uses.contains(id),
                    "{at}: tool_result.tool_use_id `{id}` does not answer a tool_use in the immediately preceding assistant message"
                );
            }
            if previous_role == "assistant" {
                for id in &pending_tool_uses {
                    assert!(
                        results.contains(id),
                        "{at}: tool_use id `{id}` from the preceding assistant message has no matching tool_result"
                    );
                }
            }
            pending_tool_uses.clear();
        } else if role == "assistant" {
            if previous_role == "assistant" {
                pending_tool_uses.extend(tool_use_ids(message));
            } else {
                pending_tool_uses = tool_use_ids(message);
            }
        } else {
            pending_tool_uses.clear();
        }
        previous_role = role.to_owned();
    }
}

fn validate_openai_function(value: &Value, what: &str) {
    let name = string(field(value, "name"), what);
    assert!(!name.is_empty(), "{what}: function.name must not be empty");
    assert!(
        name.len() <= 64,
        "{what}: function.name exceeds 64 characters: `{name}`"
    );
    assert!(
        name.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
        "{what}: function.name `{name}` violates the OpenAI function-name alphabet"
    );
    if let Some(parameters) = optional(value, "parameters") {
        assert!(
            parameters.is_object(),
            "{what}: parameters must be a JSON Schema object"
        );
    }
}

pub fn validate_openai_message(value: &Value, what: &str, in_request: bool) {
    let map = object(value, what);
    let role = string(field(value, "role"), what);
    assert!(
        matches!(
            role,
            "developer" | "system" | "user" | "assistant" | "tool" | "function"
        ),
        "{what}: invalid OpenAI role `{role}`"
    );
    if in_request {
        let content = map
            .get("content")
            .unwrap_or_else(|| panic!("{what}: request message missing content"));
        match role {
            "assistant" => match content {
                Value::Null => assert!(
                    map.get("tool_calls").is_some() || map.get("function_call").is_some(),
                    "{what}: assistant content may only be null with tool_calls/function_call"
                ),
                Value::String(_) => {}
                Value::Array(parts) => {
                    assert!(!parts.is_empty(), "{what}: content minItems 1");
                    for (index, part) in parts.iter().enumerate() {
                        let at = format!("{what}/content/{index}");
                        let part_type = string(field(part, "type"), &at);
                        assert!(
                            matches!(part_type, "text" | "refusal"),
                            "{at}: invalid assistant request content part `{part_type}`"
                        );
                        if part_type == "text" {
                            string(field(part, "text"), &at);
                        } else {
                            string(field(part, "refusal"), &at);
                        }
                    }
                }
                other => panic!("{what}.content invalid type {}", kind(other)),
            },
            "tool" => {
                string(field(value, "tool_call_id"), what);
                match content {
                    Value::String(_) => {}
                    Value::Array(parts) => {
                        assert!(!parts.is_empty(), "{what}: content minItems 1");
                        for (index, part) in parts.iter().enumerate() {
                            let at = format!("{what}/content/{index}");
                            assert_eq!(string(field(part, "type"), &at), "text");
                            string(field(part, "text"), &at);
                        }
                    }
                    other => panic!("{what}.content invalid type {}", kind(other)),
                }
            }
            "function" => {
                string(field(value, "name"), what);
                if let Value::Array(parts) = content {
                    for (index, part) in parts.iter().enumerate() {
                        assert_eq!(
                            string(field(part, "type"), &format!("{what}/content/{index}")),
                            "text"
                        );
                    }
                }
            }
            _ => match content {
                Value::String(_) => {}
                Value::Array(parts) => {
                    assert!(!parts.is_empty(), "{what}: content minItems 1");
                    for (index, part) in parts.iter().enumerate() {
                        let at = format!("{what}/content/{index}");
                        let part_type = string(field(part, "type"), &at);
                        match part_type {
                            "text" => {
                                string(field(part, "text"), &at);
                            }
                            "image_url" => {
                                let image = field(part, "image_url");
                                string(field(image, "url"), &at);
                                if let Some(detail) = optional(image, "detail") {
                                    let detail = string(detail, &at);
                                    assert!(
                                        matches!(detail, "auto" | "low" | "high" | "original"),
                                        "{at}: invalid image detail `{detail}`"
                                    );
                                }
                            }
                            "input_audio" => {
                                let audio = field(part, "input_audio");
                                string(field(audio, "data"), &at);
                                let format = string(field(audio, "format"), &at);
                                assert!(
                                    matches!(format, "wav" | "mp3"),
                                    "{at}: invalid input_audio format `{format}`"
                                );
                            }
                            "file" => {
                                let file = field(part, "file");
                                object(file, &at);
                                assert!(
                                    file.get("file_data").is_some()
                                        || file.get("file_id").is_some(),
                                    "{at}: file requires file_data or file_id"
                                );
                            }
                            other => panic!("{at}: invalid user content part `{other}`"),
                        }
                    }
                }
                other => panic!("{what}.content invalid type {}", kind(other)),
            },
        }
        if let Some(calls) = optional(value, "tool_calls") {
            for (index, call) in array(calls, what).iter().enumerate() {
                let at = format!("{what}/tool_calls/{index}");
                string(field(call, "id"), &at);
                let call_type = string(field(call, "type"), &at);
                assert!(
                    matches!(call_type, "function" | "custom"),
                    "{at}: invalid tool call type `{call_type}`"
                );
                if call_type == "function" {
                    let function = field(call, "function");
                    validate_openai_function(function, &at);
                    string(field(function, "arguments"), &at);
                } else {
                    let custom = field(call, "custom");
                    string(field(custom, "name"), &at);
                    string(field(custom, "input"), &at);
                }
            }
        }
    } else {
        // Response message: content string or null, role assistant.
        assert_eq!(role, "assistant", "{what}: response role");
        match map
            .get("content")
            .unwrap_or_else(|| panic!("{what}: response message missing content"))
        {
            Value::Null | Value::String(_) => {}
            other => panic!(
                "{what}: response content must be string or null, got {}",
                kind(other)
            ),
        }
        if let Some(refusal) = optional(value, "refusal") {
            string(refusal, what);
        }
        if let Some(calls) = optional(value, "tool_calls") {
            for (index, call) in array(calls, what).iter().enumerate() {
                let at = format!("{what}/tool_calls/{index}");
                string(field(call, "id"), &at);
                let call_type = string(field(call, "type"), &at);
                if call_type == "function" {
                    let function = field(call, "function");
                    validate_openai_function(function, &at);
                    string(field(function, "arguments"), &at);
                }
            }
        }
        if let Some(audio) = optional(value, "audio") {
            object(audio, what);
        }
    }
}

/// Validate an OpenAI `POST /chat/completions` request body.
pub fn validate_openai_request(value: &Value) {
    object(value, "openai request");
    string(field(value, "model"), "openai request.model");
    let messages = array(field(value, "messages"), "messages");
    assert!(!messages.is_empty(), "messages minItems 1");
    for (index, message) in messages.iter().enumerate() {
        validate_openai_message(message, &format!("messages/{index}"), true);
    }
    if let Some(stop) = optional(value, "stop") {
        match stop {
            Value::String(_) => {}
            Value::Array(items) => {
                assert!(!items.is_empty(), "stop minItems 1");
                assert!(items.len() <= 4, "stop maxItems 4");
                for item in items {
                    string(item, "stop");
                }
            }
            other => panic!("stop must be string or array, got {}", kind(other)),
        }
    }
    for key in ["max_completion_tokens", "max_tokens", "n", "top_logprobs"] {
        if let Some(v) = optional(value, key) {
            number(v, key);
        }
    }
    for key in [
        "temperature",
        "top_p",
        "frequency_penalty",
        "presence_penalty",
    ] {
        if let Some(v) = optional(value, key) {
            number(v, key);
        }
    }
    if let Some(tools) = optional(value, "tools") {
        for (index, tool) in array(tools, "tools").iter().enumerate() {
            let at = format!("tools/{index}");
            let tool_type = string(field(tool, "type"), &at);
            match tool_type {
                "function" => validate_openai_function(field(tool, "function"), &at),
                "custom" => {
                    let custom = field(tool, "custom");
                    string(field(custom, "name"), &at);
                    if let Some(format) = optional(custom, "format") {
                        object(format, &at);
                    }
                }
                other => panic!("{at}: invalid OpenAI tool type `{other}`"),
            }
        }
    }
    if let Some(format) = optional(value, "response_format") {
        let format_type = string(field(format, "type"), "response_format");
        match format_type {
            "text" | "json_object" => {}
            "json_schema" => {
                let schema = field(format, "json_schema");
                string(field(schema, "name"), "response_format.json_schema");
                assert!(
                    field(schema, "schema").is_object(),
                    "response_format.json_schema.schema must be an object"
                );
            }
            other => panic!("invalid response_format.type `{other}`"),
        }
    }
    if let Some(choice) = optional(value, "tool_choice") {
        match choice {
            Value::String(mode) => assert!(matches!(mode.as_str(), "none" | "auto" | "required")),
            Value::Object(_) => {
                let kind = string(field(choice, "type"), "tool_choice");
                match kind {
                    "function" => {
                        string(field(field(choice, "function"), "name"), "tool_choice");
                    }
                    "custom" => {
                        string(field(field(choice, "custom"), "name"), "tool_choice");
                    }
                    "allowed_tools" => {
                        object(field(choice, "allowed_tools"), "tool_choice");
                    }
                    other => panic!("invalid tool_choice.type `{other}`"),
                }
            }
            other => panic!("tool_choice invalid type {}", kind(other)),
        }
    }
}

fn validate_anthropic_usage(value: &Value, what: &str, require_tokens: bool) {
    let map = object(value, what);
    if require_tokens {
        assert!(
            map.contains_key("input_tokens"),
            "{what}: input_tokens required"
        );
        assert!(
            map.contains_key("output_tokens"),
            "{what}: output_tokens required"
        );
    }
    for key in [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ] {
        if let Some(v) = optional(value, key) {
            assert!(number(v, what) >= 0.0, "{what}.{key} must be >= 0");
        }
    }
    if let Some(tier) = optional(value, "service_tier") {
        let tier = string(tier, what);
        assert!(
            matches!(tier, "standard" | "priority" | "batch"),
            "{what}: invalid Anthropic service_tier `{tier}`"
        );
    }
    if let Some(cache) = optional(value, "cache_creation") {
        for key in ["ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens"] {
            if let Some(v) = optional(cache, key) {
                assert!(number(v, what) >= 0.0);
            }
        }
    }
}

/// Validate an Anthropic `Message` response body.
pub fn validate_anthropic_response(value: &Value) {
    object(value, "anthropic response");
    assert_eq!(
        string(field(value, "type"), "anthropic response.type"),
        "message"
    );
    string(field(value, "id"), "anthropic response.id");
    string(field(value, "model"), "anthropic response.model");
    assert_eq!(
        string(field(value, "role"), "anthropic response.role"),
        "assistant"
    );
    let content = array(field(value, "content"), "anthropic response.content");
    for (index, block) in content.iter().enumerate() {
        validate_anthropic_block(block, &format!("content/{index}"), "assistant_response");
    }
    if let Some(stop) = optional(value, "stop_reason") {
        let stop = string(stop, "stop_reason");
        assert!(
            matches!(
                stop,
                "end_turn"
                    | "max_tokens"
                    | "stop_sequence"
                    | "tool_use"
                    | "pause_turn"
                    | "refusal"
                    | "model_context_window_exceeded"
            ),
            "invalid Anthropic stop_reason `{stop}`"
        );
    }
    if let Some(sequence) = optional(value, "stop_sequence") {
        string(sequence, "stop_sequence");
    }
    validate_anthropic_usage(field(value, "usage"), "usage", true);
}

/// Validate an OpenAI `ChatCompletion` response body.
pub fn validate_openai_response(value: &Value) {
    object(value, "openai response");
    string(field(value, "id"), "openai response.id");
    assert_eq!(
        string(field(value, "object"), "openai response.object"),
        "chat.completion"
    );
    number(field(value, "created"), "openai response.created");
    string(field(value, "model"), "openai response.model");
    let choices = array(field(value, "choices"), "choices");
    assert!(!choices.is_empty(), "choices minItems 1");
    for (index, choice) in choices.iter().enumerate() {
        let at = format!("choices/{index}");
        assert_eq!(number(field(choice, "index"), &at), index as f64);
        if let Some(reason) = optional(choice, "finish_reason") {
            let reason = string(reason, &at);
            assert!(
                matches!(
                    reason,
                    "stop" | "length" | "tool_calls" | "content_filter" | "function_call"
                ),
                "{at}: invalid finish_reason `{reason}`"
            );
        }
        validate_openai_message(field(choice, "message"), &at, false);
    }
    if let Some(usage) = optional(value, "usage") {
        object(usage, "usage");
        for key in ["prompt_tokens", "completion_tokens", "total_tokens"] {
            if let Some(v) = optional(usage, key) {
                assert!(number(v, "usage") >= 0.0);
            }
        }
    }
    if let Some(tier) = optional(value, "service_tier") {
        let tier = string(tier, "service_tier");
        assert!(
            matches!(
                tier,
                "auto" | "default" | "flex" | "scale" | "priority" | "fast"
            ),
            "invalid OpenAI service_tier `{tier}`"
        );
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub event: Option<String>,
    pub data: String,
}

/// Parse a canonical SSE body into frames. Unknown fields/grammar violations
/// panic, because every emitted frame must be valid SSE.
pub fn parse_sse(body: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    for raw in body.split("\n\n") {
        if raw.trim().is_empty() {
            continue;
        }
        let mut event = None;
        let mut data_lines: Vec<&str> = Vec::new();
        for line in raw.lines() {
            if let Some(value) = line.strip_prefix("event: ") {
                assert!(event.is_none(), "duplicate event field: {raw:?}");
                event = Some(value.to_owned());
            } else if let Some(value) = line.strip_prefix("data: ") {
                data_lines.push(value);
            } else {
                panic!("invalid SSE line in frame: {line:?}");
            }
        }
        assert!(!data_lines.is_empty(), "SSE frame without data: {raw:?}");
        frames.push(Frame {
            event,
            data: data_lines.join("\n"),
        });
    }
    frames
}

pub fn json_frames(body: &str) -> Vec<(Option<String>, Value)> {
    parse_sse(body)
        .into_iter()
        .map(|frame| {
            let value = serde_json::from_str(&frame.data)
                .unwrap_or_else(|error| panic!("invalid JSON frame {:?}: {error}", frame.data));
            (frame.event, value)
        })
        .collect()
}

/// Validate an Anthropic Messages SSE stream. Returns the parsed frames.
pub fn validate_anthropic_stream(body: &str) -> Vec<(Option<String>, Value)> {
    let frames = json_frames(body);
    assert!(!frames.is_empty(), "empty Anthropic stream");
    let known = [
        "message_start",
        "content_block_start",
        "content_block_delta",
        "content_block_stop",
        "message_delta",
        "message_stop",
        "ping",
        "error",
    ];
    let mut started = false;
    let mut stopped = false;
    let mut open: Vec<u64> = Vec::new();
    let mut next_index = 0u64;
    for (event, data) in &frames {
        let event_name = event
            .as_deref()
            .unwrap_or_else(|| panic!("Anthropic frame without event name: {data}"));
        assert!(
            known.contains(&event_name),
            "unknown Anthropic event `{event_name}`"
        );
        let ty = string(field(data, "type"), "event data");
        assert_eq!(ty, event_name, "event name/data type mismatch");
        match event_name {
            "message_start" => {
                assert!(!started, "duplicate message_start");
                let message = field(data, "message");
                assert_eq!(string(field(message, "type"), "message.type"), "message");
                assert_eq!(string(field(message, "role"), "message.role"), "assistant");
                string(field(message, "id"), "message.id");
                string(field(message, "model"), "message.model");
                assert!(
                    array(field(message, "content"), "message.content").is_empty(),
                    "message_start.content must be empty"
                );
                validate_anthropic_usage(field(message, "usage"), "message.usage", true);
                started = true;
            }
            "content_block_start" => {
                assert!(started, "content_block_start before message_start");
                assert!(!stopped, "content_block_start after message_stop");
                let index = number(field(data, "index"), "index");
                assert_eq!(
                    index, next_index as f64,
                    "content blocks must be indexed sequentially"
                );
                next_index += 1;
                open.push(index as u64);
                validate_anthropic_block(
                    field(data, "content_block"),
                    "content_block",
                    "assistant_response",
                );
            }
            "content_block_delta" => {
                let index = number(field(data, "index"), "index") as u64;
                assert!(
                    open.contains(&index),
                    "delta for closed/unknown block {index}"
                );
                let delta = field(data, "delta");
                let delta_type = string(field(delta, "type"), "delta.type");
                match delta_type {
                    "text_delta" => {
                        string(field(delta, "text"), "text_delta");
                    }
                    "input_json_delta" => {
                        string(field(delta, "partial_json"), "input_json_delta");
                    }
                    "thinking_delta" => {
                        string(field(delta, "thinking"), "thinking_delta");
                    }
                    "signature_delta" => {
                        string(field(delta, "signature"), "signature_delta");
                    }
                    "citations_delta" => {
                        object(field(delta, "citation"), "citations_delta");
                    }
                    other => panic!("unknown Anthropic delta type `{other}`"),
                }
            }
            "content_block_stop" => {
                let index = number(field(data, "index"), "index") as u64;
                assert!(
                    open.contains(&index),
                    "stop for closed/unknown block {index}"
                );
                open.retain(|value| *value != index);
            }
            "message_delta" => {
                assert!(started, "message_delta before message_start");
                let delta = field(data, "delta");
                if let Some(reason) = optional(delta, "stop_reason") {
                    let reason = string(reason, "stop_reason");
                    assert!(
                        matches!(
                            reason,
                            "end_turn"
                                | "max_tokens"
                                | "stop_sequence"
                                | "tool_use"
                                | "pause_turn"
                                | "refusal"
                                | "model_context_window_exceeded"
                        ),
                        "invalid stop_reason `{reason}`"
                    );
                }
                validate_anthropic_usage(field(data, "usage"), "message_delta.usage", false);
            }
            "message_stop" => {
                assert!(!stopped, "duplicate message_stop");
                stopped = true;
            }
            "ping" => {}
            "error" => {
                let error = field(data, "error");
                string(field(error, "type"), "error.type");
                string(field(error, "message"), "error.message");
            }
            _ => unreachable!(),
        }
    }
    assert!(started, "stream did not start with message_start");
    assert!(stopped, "stream did not end with message_stop");
    assert!(open.is_empty(), "stream ended with open content blocks");
    frames
}

/// Validate an OpenAI Chat Completions SSE stream. Returns the parsed frames
/// with `[DONE]` represented as a `None` data marker.
pub fn validate_openai_stream(body: &str) -> Vec<(Option<String>, Option<Value>)> {
    let frames = parse_sse(body);
    assert!(!frames.is_empty(), "empty OpenAI stream");
    let mut output = Vec::new();
    let mut done = false;
    for frame in &frames {
        assert!(frame.event.is_none(), "OpenAI streams use bare data frames");
        if done {
            panic!("frame after [DONE]: {:?}", frame.data);
        }
        if frame.data.trim() == "[DONE]" {
            done = true;
            output.push((None, None));
            continue;
        }
        let chunk: Value = serde_json::from_str(&frame.data)
            .unwrap_or_else(|error| panic!("invalid OpenAI chunk {:?}: {error}", frame.data));
        object(&chunk, "chunk");
        string(field(&chunk, "id"), "chunk.id");
        assert_eq!(
            string(field(&chunk, "object"), "chunk.object"),
            "chat.completion.chunk"
        );
        number(field(&chunk, "created"), "chunk.created");
        string(field(&chunk, "model"), "chunk.model");
        let choices = array(field(&chunk, "choices"), "chunk.choices");
        if choices.is_empty() {
            assert!(
                optional(&chunk, "usage").is_some_and(Value::is_object),
                "empty-choices chunk must carry usage"
            );
        }
        for (index, choice) in choices.iter().enumerate() {
            let at = format!("chunk.choice[{index}]");
            assert_eq!(number(field(choice, "index"), &at), 0.0, "{at}: index");
            if let Some(reason) = optional(choice, "finish_reason") {
                let reason = string(reason, &at);
                assert!(
                    matches!(
                        reason,
                        "stop" | "length" | "tool_calls" | "content_filter" | "function_call"
                    ),
                    "{at}: invalid finish_reason `{reason}`"
                );
            }
            let delta = field(choice, "delta");
            object(delta, &at);
            if let Some(content) = optional(delta, "content") {
                string(content, &at);
            }
            if let Some(role) = optional(delta, "role") {
                let role = string(role, &at);
                assert!(
                    matches!(role, "developer" | "system" | "user" | "assistant" | "tool"),
                    "{at}: invalid delta role `{role}`"
                );
            }
            if let Some(calls) = optional(delta, "tool_calls") {
                for (call_index, call) in array(calls, &at).iter().enumerate() {
                    let call_at = format!("{at}/tool_calls/{call_index}");
                    number(field(call, "index"), &call_at);
                    if let Some(id) = optional(call, "id") {
                        string(id, &call_at);
                    }
                    if let Some(call_type) = optional(call, "type") {
                        let call_type = string(call_type, &call_at);
                        assert!(
                            matches!(call_type, "function" | "custom"),
                            "{call_at}: invalid tool call type"
                        );
                    }
                    if let Some(function) = optional(call, "function") {
                        if let Some(name) = optional(function, "name") {
                            string(name, &call_at);
                        }
                        if let Some(arguments) = optional(function, "arguments") {
                            string(arguments, &call_at);
                        }
                    }
                }
            }
        }
        if let Some(usage) = optional(&chunk, "usage") {
            object(usage, "chunk.usage");
        }
        if let Some(tier) = optional(&chunk, "service_tier") {
            let tier = string(tier, "chunk.service_tier");
            assert!(
                matches!(
                    tier,
                    "auto" | "default" | "flex" | "scale" | "priority" | "fast"
                ),
                "invalid OpenAI service_tier `{tier}`"
            );
        }
        output.push((None, Some(chunk)));
    }
    assert!(done, "OpenAI stream did not terminate with [DONE]");
    output
}

/// Accumulate Anthropic `input_json_delta` fragments per block index.
pub fn anthropic_tool_inputs(frames: &[(Option<String>, Value)]) -> Vec<(u64, String)> {
    let mut buffers: Vec<(u64, String)> = Vec::new();
    for (event, data) in frames {
        match event.as_deref() {
            Some("content_block_start") => {
                let index = number(field(data, "index"), "index") as u64;
                if string(
                    field(field(data, "content_block"), "type"),
                    "content_block.type",
                ) == "tool_use"
                {
                    buffers.push((index, String::new()));
                }
            }
            Some("content_block_delta") => {
                let index = number(field(data, "index"), "index") as u64;
                let delta = field(data, "delta");
                if string(field(delta, "type"), "delta.type") == "input_json_delta" {
                    let text = string(field(delta, "partial_json"), "partial_json");
                    if let Some((_, buffer)) = buffers.iter_mut().find(|(i, _)| *i == index) {
                        buffer.push_str(text);
                    }
                }
            }
            _ => {}
        }
    }
    buffers
}

/// Collect OpenAI streamed tool arguments per tool-call index.
pub fn openai_tool_inputs(frames: &[(Option<String>, Option<Value>)]) -> Vec<(u64, String)> {
    let mut buffers: Vec<(u64, String)> = Vec::new();
    for (_, chunk) in frames {
        let Some(chunk) = chunk else { continue };
        let Some(choices) = chunk.get("choices").and_then(Value::as_array) else {
            continue;
        };
        for choice in choices {
            let Some(delta) = choice.get("delta") else {
                continue;
            };
            let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) else {
                continue;
            };
            for call in calls {
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
                let arguments = call
                    .get("function")
                    .and_then(|function| function.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match buffers.iter_mut().find(|(i, _)| *i == index) {
                    Some((_, buffer)) => buffer.push_str(arguments),
                    None => buffers.push((index, arguments.to_owned())),
                }
            }
        }
    }
    buffers
}
