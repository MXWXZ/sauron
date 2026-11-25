//! OpenAI Responses conversion conformance tests.
//!
//! Authority for the expectations encoded here:
//!
//! * OpenAI Responses API reference (`POST /responses` create parameters,
//!   streaming events) — <https://platform.openai.com/docs/api-reference/responses>
//! * OpenAI OpenAPI specification (`CreateResponse`, `InputItem`, `Item`,
//!   `Response`, `CustomToolCall`, `FunctionToolCall`, `ResponseUsage`,
//!   `ResponseError`) —
//!   <https://raw.githubusercontent.com/openai/openai-openapi/master/openapi.yaml>
//! * OpenAI Python SDK types (`openai.types.responses`) —
//!   `response_create_params.py`, `response.py`, `response_input_item_param.py`,
//!   `custom_tool_call_param.py`, `function_tool_param.py`,
//!   `response_text_config_param.py`, `response_usage.py` —
//!   <https://raw.githubusercontent.com/openai/openai-python/main/src/openai/types/responses/>
//! * Anthropic Messages API — <https://docs.anthropic.com/en/api/messages> — and
//!   the Anthropic Python SDK types (`MessageParam`, `ImageBlockParam`,
//!   `DocumentBlockParam`, `MessageCreateParams`).
//!
//! The Responses validators below are local and stricter than
//! `tests/support/responses.rs` (the shared validator does not check several
//! required Responses fields, e.g. `input_image.detail`, item `status`,
//! `usage` details, and required response-object members).

mod support;

use nazgul::{Direction, Error, Loss, LossKind};
use serde_json::{Map, Value, json};
use support::*;

// ---------------------------------------------------------------------------
// Local strict Responses wire validators
// ---------------------------------------------------------------------------

/// Documented `ResponseCreateParamsBase` fields (OpenAI Python SDK, and the
/// `CreateResponse` composition of the OpenAPI spec).
const RESPONSES_CREATE_KEYS: &[&str] = &[
    "access_programs",
    "background",
    "background_options",
    "context_management",
    "conversation",
    "image",
    "include",
    "input",
    "instructions",
    "max_output_tokens",
    "max_tool_calls",
    "metadata",
    "model",
    "moderation",
    "parallel_tool_calls",
    "previous_response_id",
    "prompt",
    "prompt_cache_key",
    "prompt_cache_options",
    "prompt_cache_retention",
    "reasoning",
    "safety_identifier",
    "service_tier",
    "store",
    "stream",
    "stream_options",
    "temperature",
    "text",
    "tool_choice",
    "tools",
    "top_logprobs",
    "top_p",
    "truncation",
    "user",
];

const RESPONSES_CREATE_REQUIRED: &[&str] = &["model", "input"];

/// Documented `Response` object members (OpenAPI `Response` + `ResponseProperties`
/// + `ModelResponseProperties`).
const RESPONSES_RESPONSE_KEYS: &[&str] = &[
    "access_programs",
    "background",
    "completed_at",
    "conversation",
    "created_at",
    "error",
    "id",
    "image",
    "incomplete_details",
    "input_transformations",
    "instructions",
    "max_output_tokens",
    "max_tool_calls",
    "metadata",
    "model",
    "moderation",
    "object",
    "output",
    "output_text",
    "parallel_tool_calls",
    "previous_response_id",
    "prompt",
    "prompt_cache_diagnostics",
    "prompt_cache_key",
    "prompt_cache_options",
    "prompt_cache_retention",
    "reasoning",
    "safety_identifier",
    "service_tier",
    "status",
    "temperature",
    "text",
    "tool_choice",
    "tool_usage",
    "tools",
    "top_logprobs",
    "top_p",
    "truncation",
    "usage",
    "user",
];

/// Members the OpenAPI spec marks `required` on `Response`.
const RESPONSES_RESPONSE_REQUIRED: &[&str] = &[
    "access_programs",
    "created_at",
    "error",
    "id",
    "incomplete_details",
    "instructions",
    "metadata",
    "model",
    "object",
    "output",
    "parallel_tool_calls",
    "tool_choice",
    "tools",
    "temperature",
    "top_p",
];

const RESPONSES_SERVICE_TIERS: &[&str] = &[
    "auto",
    "default",
    "flex",
    "scale",
    "priority",
    "fast",
    "ultrafast",
];

const RESPONSES_STATUSES: &[&str] = &[
    "completed",
    "failed",
    "in_progress",
    "cancelled",
    "queued",
    "incomplete",
];

fn expect_enum(value: &Value, allowed: &[&str], path: &str) {
    one_of(value, allowed, path);
}

fn expect_string_map(value: &Value, path: &str) {
    for (key, value) in object(value, path) {
        string(value, &format!("{path}/{key}"));
    }
}

fn expect_prompt_cache_options(value: &Value, path: &str) {
    let options = object(value, path);
    keys(options, &["mode", "ttl"], &[], path);
    if let Some(mode) = options.get("mode") {
        expect_enum(mode, &["implicit", "explicit"], &format!("{path}/mode"));
    }
    if let Some(ttl) = options.get("ttl") {
        expect_enum(ttl, &["30m", "12h"], &format!("{path}/ttl"));
    }
}

fn expect_cache_breakpoint(part: &Map<String, Value>, path: &str) {
    let Some(value) = part.get("prompt_cache_breakpoint") else {
        return;
    };
    if value.is_null() {
        return;
    }
    let breakpoint = object(value, &format!("{path}/prompt_cache_breakpoint"));
    keys(
        breakpoint,
        &["mode", "ttl"],
        &["mode"],
        &format!("{path}/prompt_cache_breakpoint"),
    );
    expect_enum(
        &breakpoint["mode"],
        &["explicit"],
        &format!("{path}/prompt_cache_breakpoint/mode"),
    );
    if let Some(ttl) = breakpoint.get("ttl") {
        expect_enum(
            ttl,
            &["30m", "12h"],
            &format!("{path}/prompt_cache_breakpoint/ttl"),
        );
    }
}

/// Validate an `input` content part (`ResponseInputContent` or output content
/// replayed as input).
fn expect_responses_content_part(value: &Value, path: &str) {
    let part = object(value, path);
    let kind = string(
        part.get("type")
            .unwrap_or_else(|| panic!("{path}: missing content part type")),
        &format!("{path}/type"),
    );
    match kind {
        "input_text" => {
            keys(
                part,
                &["type", "text", "prompt_cache_breakpoint"],
                &["type", "text"],
                path,
            );
            string(&part["text"], &format!("{path}/text"));
            expect_cache_breakpoint(part, path);
        }
        "output_text" => {
            keys(
                part,
                &["type", "text", "annotations", "logprobs"],
                &["type", "text", "annotations", "logprobs"],
                path,
            );
            string(&part["text"], &format!("{path}/text"));
            array(&part["annotations"], &format!("{path}/annotations"));
            array(&part["logprobs"], &format!("{path}/logprobs"));
        }
        "refusal" => {
            keys(part, &["type", "refusal"], &["type", "refusal"], path);
            string(&part["refusal"], &format!("{path}/refusal"));
        }
        "input_image" => {
            keys(
                part,
                &[
                    "type",
                    "image_url",
                    "file_id",
                    "detail",
                    "prompt_cache_breakpoint",
                ],
                // `ResponseInputImageParam.detail` is a required field.
                &["type", "detail"],
                path,
            );
            if let Some(image_url) = part.get("image_url").filter(|value| !value.is_null()) {
                string(image_url, &format!("{path}/image_url"));
            }
            if let Some(file_id) = part.get("file_id").filter(|value| !value.is_null()) {
                string(file_id, &format!("{path}/file_id"));
            }
            assert!(
                part.get("image_url").is_some_and(|value| !value.is_null())
                    || part.get("file_id").is_some_and(|value| !value.is_null()),
                "{path}: input_image requires image_url or file_id"
            );
            expect_enum(
                &part["detail"],
                &["auto", "low", "high", "original"],
                &format!("{path}/detail"),
            );
            expect_cache_breakpoint(part, path);
        }
        "input_file" => {
            keys(
                part,
                &[
                    "type",
                    "file_id",
                    "filename",
                    "file_data",
                    "file_url",
                    "detail",
                    "prompt_cache_breakpoint",
                ],
                &["type"],
                path,
            );
            for key in ["file_id", "filename", "file_data", "file_url"] {
                if let Some(value) = part.get(key).filter(|value| !value.is_null()) {
                    string(value, &format!("{path}/{key}"));
                }
            }
            assert!(
                ["file_id", "file_data", "file_url"]
                    .iter()
                    .any(|key| part.get(*key).is_some_and(|value| !value.is_null())),
                "{path}: input_file requires one of file_id, file_data or file_url"
            );
            if let Some(detail) = part.get("detail").filter(|value| !value.is_null()) {
                // `ResponseInputFileParam.detail` only allows auto/low/high.
                expect_enum(detail, &["auto", "low", "high"], &format!("{path}/detail"));
            }
            expect_cache_breakpoint(part, path);
        }
        "input_audio" => {
            keys(
                part,
                &["type", "input_audio"],
                &["type", "input_audio"],
                path,
            );
            let audio = object(&part["input_audio"], &format!("{path}/input_audio"));
            keys(
                audio,
                &["data", "format"],
                &["data", "format"],
                &format!("{path}/input_audio"),
            );
            string(&audio["data"], &format!("{path}/input_audio/data"));
            expect_enum(
                &audio["format"],
                &["mp3", "wav"],
                &format!("{path}/input_audio/format"),
            );
        }
        other => panic!("{path}: unexpected Responses content part type {other:?}"),
    }
}

fn expect_input_message_content(value: &Value, path: &str) {
    match value {
        Value::String(_) => {}
        Value::Array(parts) => {
            for (index, part) in parts.iter().enumerate() {
                expect_responses_content_part(part, &format!("{path}/{index}"));
            }
        }
        other => panic!("{path}: expected string or array, found {other:?}"),
    }
}

fn expect_reasoning_parts(value: &Value, kind: &str, path: &str) {
    for (index, part) in array(value, path).iter().enumerate() {
        let part = object(part, &format!("{path}/{index}"));
        keys(
            part,
            &["type", "text"],
            &["type", "text"],
            &format!("{path}/{index}"),
        );
        one_of(&part["type"], &[kind], &format!("{path}/{index}/type"));
        string(&part["text"], &format!("{path}/{index}/text"));
    }
}

/// Validate a Responses `InputItem` member as emitted by nazgul.
fn expect_responses_input_item(value: &Value, path: &str) {
    let item = object(value, path);
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("message");
    match kind {
        "message" => {
            keys(
                item,
                &["type", "id", "role", "content", "status", "phase"],
                &["role", "content"],
                path,
            );
            let role = one_of(
                &item["role"],
                &["user", "assistant", "system", "developer"],
                &format!("{path}/role"),
            );
            if item.contains_key("type") {
                // `message` items without `type` are `EasyInputMessage`; with a
                // type they are `InputMessage`/`OutputMessage` members.
                if role == "assistant" {
                    // OutputMessage requires status and id.
                    string(&item["id"], &format!("{path}/id"));
                    expect_enum(
                        &item["status"],
                        &["in_progress", "completed", "incomplete"],
                        &format!("{path}/status"),
                    );
                } else {
                    expect_enum(
                        &item["role"],
                        &["user", "system", "developer"],
                        &format!("{path}/role"),
                    );
                }
            }
            expect_input_message_content(&item["content"], &format!("{path}/content"));
        }
        "function_call" => {
            keys(
                item,
                &[
                    "type",
                    "id",
                    "call_id",
                    "name",
                    "arguments",
                    "status",
                    "caller",
                    "namespace",
                ],
                &["type", "call_id", "name", "arguments"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["arguments"], &format!("{path}/arguments"));
            if let Some(status) = item.get("status") {
                expect_enum(
                    status,
                    &["in_progress", "completed", "incomplete"],
                    &format!("{path}/status"),
                );
            }
        }
        "custom_tool_call" => {
            // `status` is accepted when a returned output item is replayed as
            // input; `CustomToolCallResource` carries it.
            keys(
                item,
                &[
                    "type",
                    "id",
                    "call_id",
                    "name",
                    "input",
                    "status",
                    "caller",
                    "namespace",
                ],
                &["type", "call_id", "name", "input"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["input"], &format!("{path}/input"));
            if let Some(status) = item.get("status") {
                expect_enum(
                    status,
                    &["in_progress", "completed", "incomplete"],
                    &format!("{path}/status"),
                );
            }
        }
        "function_call_output" | "custom_tool_call_output" => {
            keys(
                item,
                &[
                    "type",
                    "id",
                    "call_id",
                    "output",
                    "status",
                    "caller",
                    "name",
                    "namespace",
                ],
                &["type", "call_id", "output"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            expect_input_message_content(&item["output"], &format!("{path}/output"));
        }
        "reasoning" => {
            keys(
                item,
                &[
                    "type",
                    "id",
                    "summary",
                    "content",
                    "encrypted_content",
                    "status",
                ],
                &["type", "id", "summary"],
                path,
            );
            string(&item["id"], &format!("{path}/id"));
            expect_reasoning_parts(&item["summary"], "summary_text", &format!("{path}/summary"));
            if let Some(content) = item.get("content").filter(|value| !value.is_null()) {
                expect_reasoning_parts(content, "reasoning_text", &format!("{path}/content"));
            }
            if let Some(encrypted) = item
                .get("encrypted_content")
                .filter(|value| !value.is_null())
            {
                string(encrypted, &format!("{path}/encrypted_content"));
            }
        }
        other => panic!("{path}: unexpected Responses input item type {other:?}"),
    }
}

fn expect_responses_tool(value: &Value, path: &str) {
    let tool = object(value, path);
    let kind = one_of(
        &tool["type"],
        &["function", "custom"],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "function" => {
            keys(
                tool,
                &["type", "name", "description", "parameters", "strict"],
                &["type", "name", "parameters", "strict"],
                path,
            );
            string(&tool["name"], &format!("{path}/name"));
            object(&tool["parameters"], &format!("{path}/parameters"));
            boolean(&tool["strict"], &format!("{path}/strict"));
            if let Some(description) = tool.get("description") {
                string(description, &format!("{path}/description"));
            }
        }
        "custom" => {
            keys(
                tool,
                &["type", "name", "description", "format"],
                &["type", "name"],
                path,
            );
            string(&tool["name"], &format!("{path}/name"));
            if let Some(format) = tool.get("format") {
                object(format, &format!("{path}/format"));
            }
        }
        _ => unreachable!(),
    }
}

fn expect_responses_tool_choice(value: &Value, path: &str) {
    if value.is_string() {
        expect_enum(value, &["none", "auto", "required"], path);
        return;
    }
    let choice = object(value, path);
    match one_of(
        &choice["type"],
        &["function", "custom", "allowed_tools"],
        &format!("{path}/type"),
    )
    .as_str()
    {
        "function" | "custom" => {
            keys(choice, &["type", "name"], &["type", "name"], path);
            string(&choice["name"], &format!("{path}/name"));
        }
        "allowed_tools" => {
            keys(
                choice,
                &["type", "mode", "tools"],
                &["type", "mode", "tools"],
                path,
            );
            expect_enum(
                &choice["mode"],
                &["auto", "required"],
                &format!("{path}/mode"),
            );
            for (index, tool) in array(&choice["tools"], &format!("{path}/tools"))
                .iter()
                .enumerate()
            {
                let tool = object(tool, &format!("{path}/tools/{index}"));
                keys(
                    tool,
                    &["type", "name"],
                    &["type", "name"],
                    &format!("{path}/tools/{index}"),
                );
                string(&tool["name"], &format!("{path}/tools/{index}/name"));
            }
        }
        _ => unreachable!(),
    }
}

fn expect_responses_text_config(value: &Value, path: &str) {
    let text = object(value, path);
    keys(text, &["format", "verbosity"], &[], path);
    if let Some(verbosity) = text.get("verbosity") {
        expect_enum(
            verbosity,
            &["low", "medium", "high"],
            &format!("{path}/verbosity"),
        );
    }
    let Some(format) = text.get("format") else {
        return;
    };
    let format = object(format, &format!("{path}/format"));
    let kind = one_of(
        &format["type"],
        &["text", "json_object", "json_schema"],
        &format!("{path}/format/type"),
    );
    match kind.as_str() {
        "text" | "json_object" => keys(format, &["type"], &["type"], &format!("{path}/format")),
        "json_schema" => {
            keys(
                format,
                &["type", "name", "description", "schema", "strict"],
                &["type", "name", "schema"],
                &format!("{path}/format"),
            );
            string(&format["name"], &format!("{path}/format/name"));
            object(&format["schema"], &format!("{path}/format/schema"));
            if let Some(strict) = format.get("strict") {
                boolean(strict, &format!("{path}/format/strict"));
            }
        }
        _ => unreachable!(),
    }
}

fn expect_responses_reasoning(value: &Value, path: &str) {
    let reasoning = object(value, path);
    keys(reasoning, &["effort", "summary"], &[], path);
    if let Some(effort) = reasoning.get("effort") {
        expect_enum(
            effort,
            &["none", "minimal", "low", "medium", "high", "xhigh", "max"],
            &format!("{path}/effort"),
        );
    }
    if let Some(summary) = reasoning.get("summary") {
        expect_enum(
            summary,
            &["auto", "concise", "detailed"],
            &format!("{path}/summary"),
        );
    }
}

/// Validate a `POST /responses` request body against the documented create
/// parameters and input item union.
fn expect_responses_create(body: &Value) {
    let map = object(body, "responses request");
    keys(
        map,
        RESPONSES_CREATE_KEYS,
        RESPONSES_CREATE_REQUIRED,
        "responses request",
    );
    string(&map["model"], "request/model");
    match &map["input"] {
        Value::String(_) => {}
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                expect_responses_input_item(item, &format!("request/input/{index}"));
            }
        }
        other => panic!("request/input: expected string or array, found {other:?}"),
    }
    if let Some(value) = map.get("instructions") {
        string(value, "request/instructions");
    }
    if let Some(value) = map.get("max_output_tokens") {
        // Documented minimum is 16.
        assert!(
            integer(value, "request/max_output_tokens") >= 16,
            "request/max_output_tokens: must be at least 16"
        );
    }
    if let Some(value) = map.get("temperature") {
        let value = number(value, "request/temperature");
        assert!(
            (0.0..=2.0).contains(&value),
            "request/temperature: must be between 0 and 2"
        );
    }
    if let Some(value) = map.get("top_p") {
        let value = number(value, "request/top_p");
        assert!(
            (0.0..=1.0).contains(&value),
            "request/top_p: must be between 0 and 1"
        );
    }
    if let Some(value) = map.get("top_logprobs") {
        let value = integer(value, "request/top_logprobs");
        assert!(
            (0..=20).contains(&value),
            "request/top_logprobs: must be between 0 and 20"
        );
    }
    if let Some(stream) = map.get("stream") {
        boolean(stream, "request/stream");
    }
    if let Some(options) = map.get("stream_options") {
        let options = object(options, "request/stream_options");
        keys(
            options,
            &["include_obfuscation"],
            &[],
            "request/stream_options",
        );
    }
    if let Some(tools) = map.get("tools") {
        for (index, tool) in array(tools, "request/tools").iter().enumerate() {
            expect_responses_tool(tool, &format!("request/tools/{index}"));
        }
    }
    if let Some(choice) = map.get("tool_choice") {
        expect_responses_tool_choice(choice, "request/tool_choice");
    }
    if let Some(parallel) = map.get("parallel_tool_calls") {
        boolean(parallel, "request/parallel_tool_calls");
    }
    if let Some(reasoning) = map.get("reasoning") {
        expect_responses_reasoning(reasoning, "request/reasoning");
    }
    if let Some(text) = map.get("text") {
        expect_responses_text_config(text, "request/text");
    }
    if let Some(metadata) = map.get("metadata") {
        expect_string_map(metadata, "request/metadata");
    }
    for key in ["user", "safety_identifier", "prompt_cache_key"] {
        if let Some(value) = map.get(key) {
            string(value, &format!("request/{key}"));
        }
    }
    if let Some(options) = map.get("prompt_cache_options") {
        expect_prompt_cache_options(options, "request/prompt_cache_options");
    }
    if let Some(retention) = map.get("prompt_cache_retention") {
        expect_enum(
            retention,
            &["in_memory", "24h"],
            "request/prompt_cache_retention",
        );
    }
    if let Some(tier) = map.get("service_tier") {
        expect_enum(tier, RESPONSES_SERVICE_TIERS, "request/service_tier");
    }
    if let Some(store) = map.get("store") {
        boolean(store, "request/store");
    }
    if let Some(moderation) = map.get("moderation") {
        let moderation = object(moderation, "request/moderation");
        string(&moderation["model"], "request/moderation/model");
    }
}

fn expect_responses_output_item(value: &Value, path: &str) {
    let item = object(value, path);
    let kind = one_of(
        &item["type"],
        &["message", "reasoning", "function_call", "custom_tool_call"],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "message" => {
            keys(
                item,
                &["type", "id", "role", "status", "content"],
                &["type", "id", "role", "status", "content"],
                path,
            );
            string(&item["id"], &format!("{path}/id"));
            assert_eq!(
                string(&item["role"], &format!("{path}/role")),
                "assistant",
                "{path}/role: output messages are assistant messages"
            );
            expect_enum(
                &item["status"],
                &["in_progress", "completed", "incomplete"],
                &format!("{path}/status"),
            );
            for (index, part) in array(&item["content"], &format!("{path}/content"))
                .iter()
                .enumerate()
            {
                expect_responses_content_part(part, &format!("{path}/content/{index}"));
            }
        }
        "reasoning" => {
            keys(
                item,
                &[
                    "type",
                    "id",
                    "summary",
                    "content",
                    "encrypted_content",
                    "status",
                ],
                &["type", "id", "summary", "status"],
                path,
            );
            string(&item["id"], &format!("{path}/id"));
            expect_reasoning_parts(&item["summary"], "summary_text", &format!("{path}/summary"));
            if let Some(content) = item.get("content").filter(|value| !value.is_null()) {
                expect_reasoning_parts(content, "reasoning_text", &format!("{path}/content"));
            }
            if let Some(encrypted) = item
                .get("encrypted_content")
                .filter(|value| !value.is_null())
            {
                string(encrypted, &format!("{path}/encrypted_content"));
            }
            expect_enum(
                &item["status"],
                &["in_progress", "completed", "incomplete"],
                &format!("{path}/status"),
            );
        }
        "function_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "arguments", "status"],
                &["type", "id", "call_id", "name", "arguments", "status"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["arguments"], &format!("{path}/arguments"));
            expect_enum(
                &item["status"],
                &["in_progress", "completed", "incomplete"],
                &format!("{path}/status"),
            );
        }
        "custom_tool_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "input", "status"],
                &["type", "id", "call_id", "name", "input", "status"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["input"], &format!("{path}/input"));
            expect_enum(
                &item["status"],
                &["in_progress", "completed", "incomplete"],
                &format!("{path}/status"),
            );
        }
        _ => unreachable!(),
    }
}

fn expect_responses_usage(value: &Value, path: &str) {
    let usage = object(value, path);
    keys(
        usage,
        &[
            "input_tokens",
            "input_tokens_details",
            "output_tokens",
            "output_tokens_details",
            "total_tokens",
        ],
        &[
            "input_tokens",
            "input_tokens_details",
            "output_tokens",
            "output_tokens_details",
            "total_tokens",
        ],
        path,
    );
    integer(&usage["input_tokens"], &format!("{path}/input_tokens"));
    integer(&usage["output_tokens"], &format!("{path}/output_tokens"));
    integer(&usage["total_tokens"], &format!("{path}/total_tokens"));
    let input = object(
        &usage["input_tokens_details"],
        &format!("{path}/input_tokens_details"),
    );
    keys(
        input,
        &[
            "cached_tokens",
            "cache_write_tokens",
            "cache_write_tokens_details",
        ],
        &["cached_tokens", "cache_write_tokens"],
        &format!("{path}/input_tokens_details"),
    );
    integer(
        &input["cached_tokens"],
        &format!("{path}/input_tokens_details/cached_tokens"),
    );
    integer(
        &input["cache_write_tokens"],
        &format!("{path}/input_tokens_details/cache_write_tokens"),
    );
    if let Some(details) = input.get("cache_write_tokens_details") {
        let details = object(
            details,
            &format!("{path}/input_tokens_details/cache_write_tokens_details"),
        );
        keys(
            details,
            &["ttl_30m_tokens", "ttl_12h_tokens"],
            &["ttl_30m_tokens", "ttl_12h_tokens"],
            &format!("{path}/input_tokens_details/cache_write_tokens_details"),
        );
        integer(
            &details["ttl_30m_tokens"],
            &format!("{path}/input_tokens_details/cache_write_tokens_details/ttl_30m_tokens"),
        );
        integer(
            &details["ttl_12h_tokens"],
            &format!("{path}/input_tokens_details/cache_write_tokens_details/ttl_12h_tokens"),
        );
    }
    let output = object(
        &usage["output_tokens_details"],
        &format!("{path}/output_tokens_details"),
    );
    keys(
        output,
        &["reasoning_tokens"],
        &["reasoning_tokens"],
        &format!("{path}/output_tokens_details"),
    );
    integer(
        &output["reasoning_tokens"],
        &format!("{path}/output_tokens_details/reasoning_tokens"),
    );
}

/// Validate a Responses `response` object against the documented schema.
fn expect_responses_response(body: &Value) {
    let map = object(body, "response");
    keys(
        map,
        RESPONSES_RESPONSE_KEYS,
        RESPONSES_RESPONSE_REQUIRED,
        "response",
    );
    string(&map["id"], "response/id");
    assert_eq!(
        string(&map["object"], "response/object"),
        "response",
        "response/object must be the literal `response`"
    );
    number(&map["created_at"], "response/created_at");
    expect_enum(&map["status"], RESPONSES_STATUSES, "response/status");
    assert!(
        map["error"].is_null(),
        "response/error must be null on a successful response"
    );
    if let Some(details) = map
        .get("incomplete_details")
        .filter(|value| !value.is_null())
    {
        let details = object(details, "response/incomplete_details");
        keys(
            details,
            &["reason"],
            &["reason"],
            "response/incomplete_details",
        );
        expect_enum(
            &details["reason"],
            &[
                "max_output_tokens",
                "max_messages",
                "content_filter",
                "steered",
            ],
            "response/incomplete_details/reason",
        );
    }
    assert!(
        map.get("instructions").is_some(),
        "response/instructions is a required member (null, string or item list)"
    );
    if let Some(instructions) = map.get("instructions").filter(|value| !value.is_null()) {
        match instructions {
            Value::String(_) => {}
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    expect_responses_input_item(item, &format!("response/instructions/{index}"));
                }
            }
            other => panic!("response/instructions: unexpected value {other:?}"),
        }
    }
    string(&map["model"], "response/model");
    for (index, item) in array(&map["output"], "response/output").iter().enumerate() {
        expect_responses_output_item(item, &format!("response/output/{index}"));
    }
    boolean(&map["parallel_tool_calls"], "response/parallel_tool_calls");
    expect_string_map(&map["metadata"], "response/metadata");
    if let Some(choice) = map.get("tool_choice") {
        expect_responses_tool_choice(choice, "response/tool_choice");
    }
    for (index, tool) in array(&map["tools"], "response/tools").iter().enumerate() {
        expect_responses_tool(tool, &format!("response/tools/{index}"));
    }
    number(&map["temperature"], "response/temperature");
    number(&map["top_p"], "response/top_p");
    if let Some(tier) = map.get("service_tier").filter(|value| !value.is_null()) {
        expect_enum(tier, RESPONSES_SERVICE_TIERS, "response/service_tier");
    }
    if let Some(usage) = map.get("usage").filter(|value| !value.is_null()) {
        expect_responses_usage(usage, "response/usage");
    }
}

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

fn responses_to_chat_request(body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_input(RESPONSES, OPENAI, body);
    validate_openai_request(&target);
    assert_openai_tool_pairing(&target);
    (target, losses)
}

fn responses_to_anthropic_request(body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_input(RESPONSES, ANTHROPIC, body);
    validate_anthropic_request(&target);
    assert_anthropic_tool_pairing(&target);
    (target, losses)
}

fn to_responses_request(from: nazgul::Format, body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_input(from, RESPONSES, body);
    expect_responses_create(&target);
    (target, losses)
}

/// Local Chat Completions completion validator. `tests/support` predates custom
/// tool calls in `message.tool_calls` (`ChatCompletionMessageCustomToolCall`).
fn expect_chat_completion(body: &Value) {
    let map = object(body, "chat completion");
    assert_eq!(
        string(&map["object"], "chat completion/object"),
        "chat.completion"
    );
    string(&map["id"], "chat completion/id");
    integer(&map["created"], "chat completion/created");
    string(&map["model"], "chat completion/model");
    let choices = array(&map["choices"], "chat completion/choices");
    assert!(
        !choices.is_empty(),
        "chat completion/choices must not be empty"
    );
    for (index, choice) in choices.iter().enumerate() {
        let choice = object(choice, &format!("chat completion/choices/{index}"));
        integer(
            &choice["index"],
            &format!("chat completion/choices/{index}/index"),
        );
        one_of(
            &choice["finish_reason"],
            &[
                "stop",
                "length",
                "tool_calls",
                "content_filter",
                "function_call",
            ],
            &format!("chat completion/choices/{index}/finish_reason"),
        );
        let message = object(
            &choice["message"],
            &format!("chat completion/choices/{index}/message"),
        );
        assert_eq!(
            string(
                &message["role"],
                &format!("chat completion/choices/{index}/message/role")
            ),
            "assistant"
        );
        if let Some(calls) = message.get("tool_calls") {
            for (call_index, call) in array(calls, "tool_calls").iter().enumerate() {
                let call = object(call, &format!("tool_calls/{call_index}"));
                let kind = one_of(
                    &call["type"],
                    &["function", "custom"],
                    &format!("tool_calls/{call_index}/type"),
                );
                string(&call["id"], &format!("tool_calls/{call_index}/id"));
                match kind.as_str() {
                    "function" => {
                        let function = object(
                            &call["function"],
                            &format!("tool_calls/{call_index}/function"),
                        );
                        string(
                            &function["name"],
                            &format!("tool_calls/{call_index}/function/name"),
                        );
                        string(
                            &function["arguments"],
                            &format!("tool_calls/{call_index}/function/arguments"),
                        );
                    }
                    _ => {
                        let custom =
                            object(&call["custom"], &format!("tool_calls/{call_index}/custom"));
                        string(
                            &custom["name"],
                            &format!("tool_calls/{call_index}/custom/name"),
                        );
                        string(
                            &custom["input"],
                            &format!("tool_calls/{call_index}/custom/input"),
                        );
                    }
                }
            }
        }
    }
    if let Some(usage) = map.get("usage").filter(|value| !value.is_null()) {
        let usage = object(usage, "chat completion/usage");
        integer(
            &usage["prompt_tokens"],
            "chat completion/usage/prompt_tokens",
        );
        integer(
            &usage["completion_tokens"],
            "chat completion/usage/completion_tokens",
        );
        integer(&usage["total_tokens"], "chat completion/usage/total_tokens");
    }
}

fn responses_to_chat_response(body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_output(RESPONSES, OPENAI, body);
    expect_chat_completion(&target);
    (target, losses)
}

fn responses_to_anthropic_response(body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_output(RESPONSES, ANTHROPIC, body);
    validate_anthropic_message(&target);
    (target, losses)
}

fn to_responses_response(from: nazgul::Format, body: &Value) -> (Value, Vec<Loss>) {
    let (target, losses) = convert_output(from, RESPONSES, body);
    expect_responses_response(&target);
    (target, losses)
}

/// Every reported loss must have a distinct path: one correct JSON-Pointer loss
/// per unavoidable loss.
fn assert_unique_loss_paths(losses: &[Loss]) {
    let mut seen = std::collections::BTreeSet::new();
    for loss in losses {
        assert!(
            seen.insert(loss.path.clone()),
            "duplicate loss for path {:?}: {}",
            loss.path,
            describe_losses(losses)
        );
    }
}

fn chat_request(messages: Value, extra: Value) -> Value {
    let mut body = json!({"model": "m", "messages": messages});
    merge_extra(&mut body, extra);
    body
}

fn anthropic_request(messages: Value, extra: Value) -> Value {
    let mut body = json!({"model": "m", "max_tokens": 64, "messages": messages});
    merge_extra(&mut body, extra);
    body
}

fn merge_extra(body: &mut Value, extra: Value) {
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            body.insert(key.clone(), value.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Responses request -> Chat Completions / Anthropic Messages
// ---------------------------------------------------------------------------

#[test]
fn responses_request_shared_fields_map_to_chat() {
    let (chat, losses) = responses_to_chat_request(&json!({
        "model": "gpt-5",
        "instructions": "be terse",
        "input": "hi",
        "max_output_tokens": 100,
        "temperature": 0.5,
        "top_p": 0.9,
        "stream": true,
        "stream_options": {"include_obfuscation": false},
        "reasoning": {"effort": "high"},
        "text": {
            "format": {"type": "json_schema", "name": "out", "schema": {"type": "object"}, "strict": false},
            "verbosity": "low"
        },
        "tools": [
            {"type": "function", "name": "f", "description": "d", "parameters": {"type": "object"}, "strict": true},
            {"type": "custom", "name": "c", "format": {"type": "grammar", "definition": "x", "syntax": "lark"}}
        ],
        "tool_choice": {"type": "function", "name": "f"},
        "parallel_tool_calls": false,
        "metadata": {"trace": "t"},
        "user": "u",
        "safety_identifier": "s",
        "prompt_cache_key": "k",
        "service_tier": "fast",
        "top_logprobs": 3,
        "store": false
    }));
    // `instructions` becomes the leading system message; the input follows.
    assert_eq!(
        chat["messages"][0],
        json!({"role": "system", "content": "be terse"})
    );
    assert_eq!(
        chat["messages"][1],
        json!({"role": "user", "content": "hi"})
    );
    assert_eq!(chat["max_completion_tokens"], 100);
    assert_eq!(chat["temperature"], 0.5);
    assert_eq!(chat["top_p"], 0.9);
    assert_eq!(chat["stream"], true);
    // `include_usage` is added when proxying a streaming request so the gateway
    // keeps usage information; `include_obfuscation` is preserved verbatim.
    assert_eq!(chat["stream_options"]["include_obfuscation"], false);
    assert_eq!(chat["stream_options"]["include_usage"], true);
    assert_eq!(chat["reasoning_effort"], "high");
    assert_eq!(chat["verbosity"], "low");
    assert_eq!(chat["response_format"]["type"], "json_schema");
    assert_eq!(chat["response_format"]["json_schema"]["name"], "out");
    assert_eq!(chat["response_format"]["json_schema"]["strict"], false);
    assert_eq!(chat["tools"][0]["function"]["name"], "f");
    assert_eq!(chat["tools"][0]["function"]["strict"], true);
    assert_eq!(chat["tools"][1]["type"], "custom");
    assert_eq!(chat["tools"][1]["custom"]["name"], "c");
    assert_eq!(
        chat["tool_choice"],
        json!({"type": "function", "function": {"name": "f"}})
    );
    assert_eq!(chat["parallel_tool_calls"], false);
    assert_eq!(chat["metadata"], json!({"trace": "t"}));
    assert_eq!(chat["user"], "u");
    assert_eq!(chat["safety_identifier"], "s");
    assert_eq!(chat["prompt_cache_key"], "k");
    assert_eq!(chat["service_tier"], "fast");
    // Responses `top_logprobs` implies Chat `logprobs: true`.
    assert_eq!(chat["logprobs"], true);
    assert_eq!(chat["top_logprobs"], 3);
    assert_eq!(chat["store"], false);
    assert!(
        losses.is_empty(),
        "all these fields are representable in Chat Completions, yet losses were reported:\n    {}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_request_items_map_to_chat_messages() {
    // Sequential (not parallel) calls: each call is immediately answered by its
    // output, which is the pairing Chat requires.
    let (chat, losses) = responses_to_chat_request(&json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "calling", "annotations": []}
            ]},
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "f", "arguments": "{\"x\":1}", "status": "completed"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
            {"type": "custom_tool_call", "call_id": "call_2", "name": "c", "input": "raw"},
            {"type": "custom_tool_call_output", "call_id": "call_2", "output": [{"type": "input_text", "text": "done"}]},
            {"type": "reasoning", "id": "rs_1", "summary": [], "content": [{"type": "reasoning_text", "text": "why"}], "encrypted_content": "enc"}
        ]
    }));
    let assistant = &chat["messages"][1];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["content"], "calling");
    // Each call item is replayed as its own assistant message.
    let function_call = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| {
            message["tool_calls"]
                .as_array()
                .is_some_and(|calls| calls.iter().any(|call| call["type"] == "function"))
        })
        .expect("a replayed assistant message carrying the function tool call");
    // The trailing reasoning item becomes its own replayed assistant message.
    let reasoning = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message.get("reasoning_content").is_some())
        .expect("a replayed assistant message carrying the reasoning content");
    assert_eq!(reasoning["reasoning_content"], "why");
    assert_eq!(function_call["tool_calls"][0]["type"], "function");
    assert_eq!(function_call["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        function_call["tool_calls"][0]["function"]["arguments"],
        "{\"x\":1}"
    );
    // A custom call is a Chat custom tool call, not a function call.
    assert_eq!(chat["messages"][4]["tool_calls"][0]["type"], "custom");
    assert_eq!(
        chat["messages"][4]["tool_calls"][0]["custom"]["input"],
        "raw"
    );
    assert_eq!(
        chat["messages"][3],
        json!({"role": "tool", "tool_call_id": "call_1", "content": "ok"})
    );
    assert_eq!(
        chat["messages"][5],
        json!({"role": "tool", "tool_call_id": "call_2", "content": "done"})
    );
    // The Anthropic thinking signature has no Chat field (reasoning content is
    // carried by the non-standard DeepSeek field, which is an approximation).
    expect_losses(
        &losses,
        &[
            ("/input/6/encrypted_content", LossKind::Dropped),
            ("/input/6/content", LossKind::Approximated),
        ],
    );
}

#[test]
fn responses_unsupported_request_fields_report_one_loss_per_field() {
    let (_, losses) = responses_to_chat_request(&json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "q"},
            {"type": "item_reference", "id": "msg_1"},
            {"type": "web_search_call", "id": "ws_1", "status": "completed"}
        ],
        "tools": [{"type": "web_search"}],
        "previous_response_id": "resp_1",
        "conversation": "conv_1",
        "background": true,
        "background_options": {"completion_window": "2h"},
        "include": ["reasoning.encrypted_content"],
        "max_tool_calls": 3,
        "truncation": "auto",
        "context_management": [{"type": "compaction"}],
        "prompt": {"id": "pmpt_1"},
        "access_programs": {"cyber": "standard"},
        "image": {"context_compression": "enabled"}
    }));
    assert_unique_loss_paths(&losses);
    let expected = [
        "/previous_response_id",
        "/conversation",
        "/background",
        "/background_options",
        "/include",
        "/max_tool_calls",
        "/truncation",
        "/context_management",
        "/prompt",
        "/access_programs",
        "/image",
        "/input/1",
        "/input/2",
        "/tools/0",
    ];
    assert_eq!(
        losses.len(),
        expected.len(),
        "every unrepresentable Responses field must be reported exactly once; got:\n    {}",
        describe_losses(&losses)
    );
    for path in expected {
        assert!(
            has_loss(&losses, path, LossKind::Dropped),
            "missing Dropped loss at {path}; reported:\n    {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_request_rejects_documented_invalid_values() {
    fn invalid_message(error: Error) -> String {
        match error {
            Error::InvalidBody { message, .. } => message,
            other => panic!("expected an InvalidBody error, got {other:?}"),
        }
    }
    // `max_output_tokens` has a documented minimum of 16 (OpenAPI `minimum: 16`).
    let message = invalid_message(convert_input_error(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": "hi", "max_output_tokens": 15}),
    ));
    assert!(
        message.contains("/max_output_tokens"),
        "expected the error to name /max_output_tokens, got {message:?}"
    );
    // `temperature` is documented as "between 0 and 2".
    let message = invalid_message(convert_input_error(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": "hi", "temperature": 2.5}),
    ));
    assert!(
        message.contains("/temperature"),
        "expected the error to name /temperature, got {message:?}"
    );
    // `top_p` is documented as "between 0 and 1".
    let message = invalid_message(convert_input_error(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": "hi", "top_p": 1.5}),
    ));
    assert!(
        message.contains("/top_p"),
        "expected the error to name /top_p, got {message:?}"
    );
    // `top_logprobs` is documented as an integer between 0 and 20.
    let message = invalid_message(convert_input_error(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": "hi", "top_logprobs": 21}),
    ));
    assert!(
        message.contains("/top_logprobs"),
        "expected the error to name /top_logprobs, got {message:?}"
    );
    // `input` must be a string or a list of input items.
    let message = invalid_message(convert_input_error(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": 5}),
    ));
    assert!(
        message.contains("/input"),
        "expected the error to name /input, got {message:?}"
    );
}

#[test]
fn responses_request_shared_fields_map_to_anthropic() {
    let (anthropic, losses) = responses_to_anthropic_request(&json!({
        "model": "gpt-5",
        "instructions": "sys",
        "input": [
            {"role": "user", "content": [
                {"type": "input_text", "text": "hi"},
                {"type": "input_image", "image_url": "https://example.com/x.png", "detail": "high"},
                {"type": "input_file", "filename": "doc.pdf", "file_data": "JVBERi0="},
                {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
            ]},
            {"role": "assistant", "content": "calling"},
            {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{\"x\":1}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok"}
        ],
        "max_output_tokens": 128,
        "temperature": 1.5,
        "top_p": 0.8,
        "reasoning": {"effort": "low", "summary": "auto"},
        "text": {"format": {"type": "json_object"}},
        "metadata": {"user_id": "u", "trace": "t"},
        "service_tier": "auto",
        "prompt_cache_options": {"mode": "implicit", "ttl": "30m"},
        "tools": [{"type": "function", "name": "f", "parameters": {"type": "object"}}],
        "tool_choice": "required",
        "parallel_tool_calls": false
    }));
    assert_eq!(
        anthropic["system"],
        json!([{"type": "text", "text": "sys"}])
    );
    assert_eq!(anthropic["max_tokens"], 128);
    // Anthropic temperature range is 0..=1.
    assert_eq!(anthropic["temperature"], 1.0);
    assert_eq!(anthropic["messages"][0]["content"][0]["text"], "hi");
    assert_eq!(anthropic["messages"][0]["content"][1]["type"], "image");
    assert_eq!(
        anthropic["messages"][0]["content"][1]["source"],
        json!({"type": "url", "url": "https://example.com/x.png"})
    );
    assert_eq!(anthropic["messages"][0]["content"][2]["type"], "document");
    // Responses message content has no audio part in Anthropic.
    assert!(
        anthropic["messages"][0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .all(|part| part["type"] != "input_audio"),
        "audio must not be emitted into an Anthropic content block"
    );
    assert_eq!(anthropic["messages"][1]["content"][0]["type"], "text");
    assert_eq!(anthropic["messages"][1]["content"][0]["text"], "calling");
    let tool_use = anthropic["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_use")
        .expect("Anthropic tool_use block for the function call");
    assert_eq!(tool_use["id"], "c1");
    assert_eq!(tool_use["name"], "f");
    let tool_result = anthropic["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result")
        .expect("Anthropic tool_result block for the function output");
    assert_eq!(tool_result["tool_use_id"], "c1");
    assert_eq!(tool_result["content"], "ok");
    assert_eq!(anthropic["output_config"]["effort"], "low");
    assert_eq!(
        anthropic["output_config"]["format"],
        json!({"type": "json_schema", "schema": {"type": "object"}})
    );
    assert_eq!(anthropic["metadata"], json!({"user_id": "u"}));
    assert_eq!(
        anthropic["tool_choice"],
        json!({"type": "any", "disable_parallel_tool_use": true})
    );
    assert_eq!(anthropic["cache_control"]["type"], "ephemeral");
    expect_losses(
        &losses,
        &[
            ("/input/0/content/1/detail", LossKind::Dropped),
            ("/input/0/content/3/input_audio", LossKind::Dropped),
            ("/temperature", LossKind::Approximated),
            ("/reasoning/summary", LossKind::Dropped),
            ("/metadata/trace", LossKind::Dropped),
            ("/store", LossKind::Dropped),
        ],
    );
}

// ---------------------------------------------------------------------------
// Chat Completions / Anthropic Messages request -> Responses
// ---------------------------------------------------------------------------

#[test]
fn chat_request_maps_to_a_documented_responses_create_body() {
    let (responses, losses) = to_responses_request(
        OPENAI,
        &chat_request(
            json!([
                {"role": "system", "content": "sys"},
                {"role": "developer", "content": "dev"},
                {"role": "user", "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "image_url", "image_url": {"url": "https://example.com/x.png"}}
                ]},
                {"role": "assistant", "content": "calling", "tool_calls": [
                    {"id": "call.1", "type": "function", "function": {"name": "f", "arguments": "{\"x\":1}"}},
                    {"id": "call_2", "type": "custom", "custom": {"name": "c", "input": "raw"}}
                ]},
                {"role": "tool", "tool_call_id": "call.1", "content": "ok"}
            ]),
            json!({
                "max_completion_tokens": 100,
                "temperature": 0.5,
                "top_p": 0.9,
                "reasoning_effort": "high",
                "response_format": {"type": "json_schema", "json_schema": {"name": "out", "schema": {"type": "object"}}},
                "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
                "tool_choice": "auto",
                "parallel_tool_calls": false,
                "metadata": {"a": "b"},
                "user": "u",
                "store": false,
                "safety_identifier": "s",
                "prompt_cache_key": "k",
                "prompt_cache_options": {"mode": "explicit", "ttl": "30m"},
                "prompt_cache_retention": "24h",
                "top_logprobs": 2,
                "logprobs": true,
                "verbosity": "low",
                "service_tier": "auto",
                "stream": true,
                "stream_options": {"include_obfuscation": true},
                "n": 1
            }),
        ),
    );
    assert_eq!(responses["instructions"], "sys");
    assert_eq!(
        responses["input"][0],
        json!({"role": "developer", "content": "dev"})
    );
    assert_eq!(responses["input"][1]["role"], "user");
    assert_eq!(
        responses["input"][1]["content"][0],
        json!({"type": "input_text", "text": "hi"})
    );
    // The Responses input_image schema requires `detail`; Chat and Anthropic
    // default to `auto`.
    assert_eq!(responses["input"][1]["content"][1]["detail"], "auto");
    assert_eq!(
        responses["input"][2],
        json!({"role": "assistant", "content": "calling"})
    );
    assert_eq!(responses["input"][3]["type"], "function_call");
    assert_eq!(responses["input"][3]["call_id"], "call.1");
    assert_eq!(responses["input"][3]["arguments"], "{\"x\":1}");
    assert_eq!(responses["input"][4]["type"], "custom_tool_call");
    assert_eq!(responses["input"][4]["input"], "raw");
    assert_eq!(responses["input"][5]["type"], "function_call_output");
    assert_eq!(responses["input"][5]["output"], "ok");
    assert_eq!(responses["max_output_tokens"], 100);
    assert_eq!(responses["temperature"], 0.5);
    assert_eq!(responses["top_p"], 0.9);
    assert_eq!(responses["reasoning"], json!({"effort": "high"}));
    assert_eq!(responses["text"]["format"]["name"], "out");
    // Chat defaults to non-strict, which Responses requires explicitly.
    assert_eq!(responses["text"]["format"]["strict"], false);
    assert_eq!(responses["text"]["verbosity"], "low");
    assert_eq!(responses["tools"][0]["strict"], false);
    assert_eq!(responses["tool_choice"], "auto");
    assert_eq!(responses["parallel_tool_calls"], false);
    assert_eq!(responses["metadata"], json!({"a": "b"}));
    assert_eq!(responses["user"], "u");
    assert_eq!(responses["store"], false);
    assert_eq!(responses["safety_identifier"], "s");
    assert_eq!(responses["prompt_cache_key"], "k");
    assert_eq!(
        responses["prompt_cache_options"],
        json!({"mode": "explicit", "ttl": "30m"})
    );
    assert_eq!(responses["prompt_cache_retention"], "24h");
    assert_eq!(responses["top_logprobs"], 2);
    assert_eq!(responses["service_tier"], "auto");
    assert_eq!(responses["stream"], true);
    assert_eq!(
        responses["stream_options"],
        json!({"include_obfuscation": true})
    );
    assert!(
        losses.is_empty(),
        "all fields of this Chat request are representable in Responses, yet losses were reported:\n    {}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_request_maps_to_a_documented_responses_create_body() {
    let (responses, losses) = to_responses_request(
        ANTHROPIC,
        &anthropic_request(
            json!([
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "why", "signature": "sig"},
                    {"type": "text", "text": "calling"},
                    {"type": "tool_use", "id": "tu_1", "name": "f", "input": {"x": 1}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "tu_1", "content": [
                        {"type": "text", "text": "ok"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}
                    ]}
                ]}
            ]),
            json!({
                "system": [{"type": "text", "text": "sys", "cache_control": {"type": "ephemeral", "ttl": "1h"}}],
                "temperature": 0.5,
                "top_p": 0.9,
                "top_k": 5,
                "stop_sequences": ["STOP"],
                "metadata": {"user_id": "u"},
                "output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}},
                "service_tier": "auto",
                "speed": "fast"
            }),
        ),
    );
    // A cache breakpoint prevents folding the system prompt into `instructions`.
    assert_eq!(responses["input"][0]["role"], "system");
    assert_eq!(
        responses["input"][0]["content"][0]["prompt_cache_breakpoint"],
        json!({"mode": "explicit", "ttl": "12h"})
    );
    assert_eq!(
        responses["input"][1],
        json!({"role": "user", "content": "hi"})
    );
    assert_eq!(responses["input"][2]["type"], "reasoning");
    assert_eq!(responses["input"][2]["encrypted_content"], "sig");
    assert_eq!(responses["input"][2]["summary"], json!([]));
    assert_eq!(
        responses["input"][2]["content"][0],
        json!({"type": "reasoning_text", "text": "why"})
    );
    assert_eq!(
        responses["input"][3],
        json!({"role": "assistant", "content": "calling"})
    );
    assert_eq!(responses["input"][4]["type"], "function_call");
    assert_eq!(responses["input"][4]["call_id"], "tu_1");
    assert_eq!(responses["input"][5]["type"], "function_call_output");
    assert_eq!(responses["input"][5]["output"][1]["type"], "input_image");
    assert_eq!(responses["max_output_tokens"], 64);
    assert_eq!(responses["temperature"], 0.5);
    assert_eq!(responses["top_p"], 0.9);
    // `metadata.user_id` is mapped to the Responses `user` field; the remaining
    // metadata map is empty, so no `metadata` member is emitted.
    assert!(
        responses.get("metadata").is_none(),
        "empty Responses metadata must be omitted: {}",
        responses["metadata"]
    );
    assert_eq!(responses["user"], "u");
    assert_eq!(responses["service_tier"], "auto");
    expect_losses(
        &losses,
        &[
            ("/system/0/cache_control", LossKind::Approximated),
            ("/top_k", LossKind::Dropped),
            ("/stop_sequences", LossKind::Dropped),
            ("/output_config/format/name", LossKind::Synthesized),
            ("/speed", LossKind::Dropped),
        ],
    );
}

#[test]
fn chat_custom_tool_definitions_and_outputs_survive_into_responses() {
    let (responses, _) = to_responses_request(
        OPENAI,
        &chat_request(
            json!([
                {"role": "user", "content": "go"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "custom", "custom": {"name": "code", "input": "print(1)"}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "done"}
            ]),
            json!({
                "tools": [{"type": "custom", "custom": {"name": "code", "format": {"type": "grammar", "grammar": {"definition": "x", "syntax": "lark"}}}}]
            }),
        ),
    );
    assert_eq!(responses["tools"][0]["type"], "custom");
    assert_eq!(responses["tools"][0]["name"], "code");
    assert_eq!(responses["input"][1]["type"], "custom_tool_call");
    assert_eq!(responses["input"][1]["input"], "print(1)");
    // The paired output must keep the custom tool flavour.
    assert_eq!(responses["input"][2]["type"], "custom_tool_call_output");
    assert_eq!(responses["input"][2]["output"], "done");
}

// ---------------------------------------------------------------------------
// Responses response -> Chat Completions / Anthropic Messages
// ---------------------------------------------------------------------------

fn rich_responses_response() -> Value {
    json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 100,
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "error": null,
        "instructions": "be terse",
        "max_output_tokens": 100,
        "model": "m",
        "output": [
            {"type": "reasoning", "id": "rs_1", "summary": [],
             "content": [{"type": "reasoning_text", "text": "why"}], "encrypted_content": "enc"},
            {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed", "content": [
                {"type": "output_text", "text": "hi", "annotations": [], "logprobs": []},
                {"type": "refusal", "refusal": "no"}
            ]},
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "f", "arguments": "{\"x\":1}", "status": "completed"},
            {"type": "custom_tool_call", "id": "ctc_1", "call_id": "call_2", "name": "c", "input": "raw"},
            {"type": "web_search_call", "id": "ws_1", "status": "completed"}
        ],
        "parallel_tool_calls": false,
        "previous_response_id": "resp_0",
        "store": true,
        "temperature": 0.5,
        "top_p": 0.5,
        "top_logprobs": 1,
        "tool_choice": {"type": "function", "name": "f"},
        "tools": [{"type": "function", "name": "f", "parameters": {"type": "object"}, "strict": true}],
        "truncation": "auto",
        "metadata": {"k": "v"},
        "service_tier": "priority",
        "usage": {
            "input_tokens": 328,
            "input_tokens_details": {"cached_tokens": 100, "cache_write_tokens": 20,
                "cache_write_tokens_details": {"ttl_30m_tokens": 20, "ttl_12h_tokens": 0}},
            "output_tokens": 52,
            "output_tokens_details": {"reasoning_tokens": 20},
            "total_tokens": 380
        }
    })
}

#[test]
fn responses_response_shared_fields_map_to_chat() {
    let (chat, losses) = responses_to_chat_response(&rich_responses_response());
    assert_eq!(chat["id"], "resp_1");
    assert_eq!(chat["object"], "chat.completion");
    assert_eq!(chat["created"], 100);
    assert_eq!(chat["model"], "m");
    assert_eq!(chat["choices"][0]["finish_reason"], "length");
    let message = &chat["choices"][0]["message"];
    assert_eq!(message["role"], "assistant");
    assert_eq!(message["content"], "hi");
    assert_eq!(message["refusal"], "no");
    assert_eq!(message["reasoning_content"], "why");
    assert_eq!(message["tool_calls"][0]["type"], "function");
    assert_eq!(message["tool_calls"][0]["id"], "call_1");
    assert_eq!(message["tool_calls"][1]["type"], "custom");
    assert_eq!(message["tool_calls"][1]["custom"]["input"], "raw");
    assert_eq!(chat["metadata"], json!({"k": "v"}));
    assert_eq!(chat["service_tier"], "priority");
    // Responses `input_tokens` include cached and cache-write tokens; Chat
    // `prompt_tokens` does too.
    assert_eq!(chat["usage"]["prompt_tokens"], 328);
    assert_eq!(chat["usage"]["completion_tokens"], 52);
    assert_eq!(chat["usage"]["total_tokens"], 380);
    assert_eq!(chat["usage"]["prompt_tokens_details"]["cached_tokens"], 100);
    assert_eq!(
        chat["usage"]["prompt_tokens_details"]["cache_write_tokens"],
        20
    );
    assert_eq!(
        chat["usage"]["completion_tokens_details"]["reasoning_tokens"],
        20
    );
    assert_unique_loss_paths(&losses);
    for path in [
        "/instructions",
        "/max_output_tokens",
        "/previous_response_id",
        "/store",
        "/tool_choice",
        "/tools",
        "/temperature",
        "/top_p",
        "/top_logprobs",
        "/parallel_tool_calls",
        "/truncation",
        "/output/4",
        "/output/0/encrypted_content",
        "/usage/input_tokens_details/cache_write_tokens_details",
    ] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "missing loss at {path}; reported:\n    {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_response_shared_fields_map_to_anthropic() {
    let mut response = rich_responses_response();
    response["incomplete_details"] = json!({"reason": "content_filter"});
    let (message, losses) = responses_to_anthropic_response(&response);
    assert_eq!(message["id"], "resp_1");
    assert_eq!(message["type"], "message");
    assert_eq!(message["role"], "assistant");
    assert_eq!(message["model"], "m");
    // Content filter has no Anthropic stop reason; `refusal` is the closest.
    assert_eq!(message["stop_reason"], "refusal");
    assert_eq!(message["content"][0]["type"], "thinking");
    assert_eq!(message["content"][0]["thinking"], "why");
    assert_eq!(message["content"][0]["signature"], "enc");
    assert_eq!(message["content"][1]["type"], "text");
    assert_eq!(message["content"][1]["text"], "hi");
    assert_eq!(message["content"][2]["type"], "text");
    assert_eq!(message["content"][2]["text"], "no");
    assert_eq!(message["content"][3]["type"], "tool_use");
    assert_eq!(message["content"][3]["id"], "call_1");
    assert_eq!(message["content"][4]["type"], "tool_use");
    assert_eq!(message["content"][4]["name"], "c");
    // Anthropic input_tokens exclude cached and cache-written tokens.
    assert_eq!(message["usage"]["input_tokens"], 208);
    assert_eq!(message["usage"]["cache_read_input_tokens"], 100);
    assert_eq!(message["usage"]["cache_creation_input_tokens"], 20);
    assert_eq!(message["usage"]["output_tokens"], 52);
    expect_losses(
        &losses,
        &[
            ("/output/1/content/1", LossKind::Approximated),
            ("/output/4", LossKind::Dropped),
            ("/status", LossKind::Approximated),
            (
                "/usage/input_tokens_details/cache_write_tokens_details",
                LossKind::Dropped,
            ),
            ("/store", LossKind::Dropped),
        ],
    );
}

#[test]
fn responses_status_and_incomplete_details_map_to_target_stop_reasons() {
    let base = json!({
        "id": "r", "object": "response", "created_at": 1, "model": "m", "error": null,
        "output": [{"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": "hi", "annotations": []}]}],
        "usage": {"input_tokens": 1, "input_tokens_details": {"cached_tokens": 0},
                  "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 2}
    });
    let cases = [
        ("completed", None, "stop", "end_turn"),
        (
            "incomplete",
            Some("max_output_tokens"),
            "length",
            "max_tokens",
        ),
        (
            "incomplete",
            Some("content_filter"),
            "content_filter",
            "refusal",
        ),
        ("incomplete", Some("max_messages"), "length", "max_tokens"),
        ("incomplete", Some("steered"), "stop", "end_turn"),
        ("failed", None, "stop", "end_turn"),
        ("cancelled", None, "stop", "end_turn"),
    ];
    for (status, reason, chat_finish, anthropic_stop) in cases {
        let mut response = base.clone();
        response["status"] = json!(status);
        match reason {
            Some(reason) => response["incomplete_details"] = json!({"reason": reason}),
            None => response["incomplete_details"] = Value::Null,
        }
        let (chat, _) = responses_to_chat_response(&response);
        assert_eq!(
            chat["choices"][0]["finish_reason"], chat_finish,
            "status={status} reason={reason:?}"
        );
        let (message, _) = responses_to_anthropic_response(&response);
        assert_eq!(
            message["stop_reason"], anthropic_stop,
            "status={status} reason={reason:?}"
        );
    }
}

#[test]
fn responses_usage_matches_documented_semantics() {
    // Responses `input_tokens` is the total input token count and includes the
    // cached and cache-written tokens (Chat `prompt_tokens` semantics).
    let response = json!({
        "id": "r", "object": "response", "created_at": 1, "status": "completed", "model": "m", "error": null,
        "output": [{"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": "hi", "annotations": []}]}],
        "usage": {
            "input_tokens": 100,
            "input_tokens_details": {"cached_tokens": 10, "cache_write_tokens": 20,
                "cache_write_tokens_details": {"ttl_30m_tokens": 20, "ttl_12h_tokens": 0}},
            "output_tokens": 5,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 105
        }
    });
    let (chat, losses) = responses_to_chat_response(&response);
    assert_eq!(chat["usage"]["prompt_tokens"], 100);
    assert_eq!(chat["usage"]["prompt_tokens_details"]["cached_tokens"], 10);
    assert_eq!(
        chat["usage"]["prompt_tokens_details"]["cache_write_tokens"],
        20
    );
    assert_eq!(chat["usage"]["total_tokens"], 105);
    assert!(
        !losses.iter().any(|loss| loss.path.starts_with("/usage")
            && loss.path != "/usage/input_tokens_details/cache_write_tokens_details"),
        "only the cache-write TTL breakdown is unrepresentable in Chat, but other usage \
         information was reported as lost:\n    {}",
        describe_losses(&losses)
    );
    let (message, _) = responses_to_anthropic_response(&response);
    assert_eq!(message["usage"]["input_tokens"], 70);
    assert_eq!(message["usage"]["cache_read_input_tokens"], 10);
    assert_eq!(message["usage"]["cache_creation_input_tokens"], 20);

    // An inconsistent `total_tokens` is recomputed and reported.
    let mut inconsistent = response.clone();
    inconsistent["usage"]["total_tokens"] = json!(999);
    let (chat, losses) = responses_to_chat_response(&inconsistent);
    assert_eq!(chat["usage"]["total_tokens"], 105);
    expect_losses(&losses, &[("/usage/total_tokens", LossKind::Approximated)]);

    // A missing usage block is synthesized for the target and reported. Chat has
    // no usage information, so the member is omitted.
    let mut missing = response.clone();
    missing["usage"] = Value::Null;
    let (chat, losses) = responses_to_chat_response(&missing);
    assert!(
        chat.get("usage").is_none_or(Value::is_null),
        "no usage was available, so no Chat usage object may be invented: {}",
        chat["usage"]
    );
    expect_losses(&losses, &[("/usage", LossKind::Synthesized)]);
}

// ---------------------------------------------------------------------------
// Chat Completions / Anthropic Messages response -> Responses
// ---------------------------------------------------------------------------

#[test]
fn chat_completion_maps_to_a_documented_response_object() {
    let (response, losses) = to_responses_response(
        OPENAI,
        &json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 100,
            "model": "m",
            "choices": [{
                "index": 0,
                "finish_reason": "content_filter",
                "logprobs": {"content": [{"token": "a", "logprob": -1.0, "bytes": [97], "top_logprobs": []}]},
                "message": {"role": "assistant", "content": "hi", "refusal": "no", "tool_calls": [
                    {"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{\"x\":1}"}},
                    {"id": "call_2", "type": "custom", "custom": {"name": "c", "input": "raw"}}
                ]}
            }],
            "usage": {"prompt_tokens": 100, "completion_tokens": 5, "total_tokens": 105,
                      "prompt_tokens_details": {"cached_tokens": 10, "cache_write_tokens": 20},
                      "completion_tokens_details": {"reasoning_tokens": 2}},
            "service_tier": "default",
            "metadata": {"k": "v"},
            "system_fingerprint": "fp_1"
        }),
    );
    assert_eq!(response["object"], "response");
    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"],
        json!({"reason": "content_filter"})
    );
    // Chat `content` and `refusal` are separate fields; both are preserved as
    // output message content parts.
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(response["output"][0]["role"], "assistant");
    assert_eq!(response["output"][0]["content"][0]["type"], "output_text");
    assert_eq!(response["output"][0]["content"][0]["text"], "hi");
    assert_eq!(
        response["output"][0]["content"][0]["logprobs"],
        json!([{"token": "a", "logprob": -1.0, "bytes": [97], "top_logprobs": []}])
    );
    assert_eq!(response["output"][0]["content"][1]["type"], "refusal");
    assert_eq!(response["output"][0]["content"][1]["refusal"], "no");
    assert_eq!(response["output"][1]["type"], "function_call");
    assert_eq!(response["output"][1]["call_id"], "call_1");
    assert_eq!(response["output"][2]["type"], "custom_tool_call");
    assert_eq!(response["output"][2]["input"], "raw");
    assert_eq!(response["usage"]["input_tokens"], 100);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        10
    );
    assert_eq!(
        response["usage"]["input_tokens_details"]["cache_write_tokens"],
        20
    );
    assert_eq!(response["usage"]["output_tokens"], 5);
    assert_eq!(response["usage"]["total_tokens"], 105);
    assert_eq!(response["metadata"], json!({"k": "v"}));
    assert_eq!(response["service_tier"], "default");
    expect_losses(&losses, &[("/system_fingerprint", LossKind::Dropped)]);
}

#[test]
fn anthropic_message_maps_to_a_documented_response_object() {
    let (response, losses) = to_responses_response(
        ANTHROPIC,
        &json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "m",
            "stop_reason": "max_tokens",
            "stop_sequence": null,
            "content": [
                {"type": "thinking", "thinking": "why", "signature": "sig"},
                {"type": "text", "text": "hi"},
                {"type": "tool_use", "id": "tu_1", "name": "f", "input": {"x": 1}}
            ],
            "usage": {"input_tokens": 5, "output_tokens": 6, "cache_read_input_tokens": 8,
                      "cache_creation_input_tokens": 7,
                      "cache_creation": {"ephemeral_5m_input_tokens": 7, "ephemeral_1h_input_tokens": 0},
                      "service_tier": "standard"}
        }),
    );
    assert_eq!(response["id"], "msg_1");
    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"],
        json!({"reason": "max_output_tokens"})
    );
    assert_eq!(response["output"][0]["type"], "reasoning");
    assert_eq!(response["output"][0]["encrypted_content"], "sig");
    assert_eq!(
        response["output"][0]["content"][0],
        json!({"type": "reasoning_text", "text": "why"})
    );
    assert_eq!(response["output"][1]["type"], "message");
    assert_eq!(response["output"][1]["content"][0]["text"], "hi");
    assert_eq!(response["output"][2]["type"], "function_call");
    assert_eq!(response["output"][2]["call_id"], "tu_1");
    assert_eq!(response["output"][2]["arguments"], "{\"x\":1}");
    // Anthropic input_tokens exclude cache reads/creations; Responses totals
    // include them.
    assert_eq!(response["usage"]["input_tokens"], 20);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        8
    );
    assert_eq!(
        response["usage"]["input_tokens_details"]["cache_write_tokens"],
        7
    );
    assert_eq!(
        response["usage"]["input_tokens_details"]["cache_write_tokens_details"],
        json!({"ttl_30m_tokens": 7, "ttl_12h_tokens": 0})
    );
    assert_eq!(response["usage"]["output_tokens"], 6);
    assert_eq!(response["usage"]["total_tokens"], 26);
    expect_losses(
        &losses,
        &[
            ("/created_at", LossKind::Synthesized),
            (
                "/usage/cache_creation/ephemeral_5m_input_tokens",
                LossKind::Approximated,
            ),
        ],
    );
}

// ---------------------------------------------------------------------------
// Error bodies
// ---------------------------------------------------------------------------

#[test]
fn responses_error_bodies_round_trip_in_both_directions() {
    let responses_error = json!({
        "error": {"message": "bad", "type": "invalid_request_error", "param": "input", "code": "invalid_value"}
    });
    // Request-side and response-side conversions both recognise the envelope.
    for direction in [Direction::Input, Direction::Output] {
        let output = nazgul::convert(direction, RESPONSES, OPENAI, &responses_error.to_string())
            .expect("Responses error body should convert to Chat");
        let body: Value = serde_json::from_str(&output.body).unwrap();
        validate_openai_error(&body);
        assert_eq!(body["error"]["message"], "bad");
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["param"], "input");
        assert_eq!(body["error"]["code"], "invalid_value");
        assert!(output.losses.is_empty());
    }
    let chat_error = json!({
        "error": {"message": "bad", "type": "invalid_request_error", "param": "input", "code": "invalid_value"}
    });
    let (target, losses) = convert_input(OPENAI, RESPONSES, &chat_error);
    support::responses::validate_responses_error(&target);
    assert!(losses.is_empty());
    let anthropic_error = json!({
        "type": "error",
        "error": {"type": "invalid_request_error", "message": "bad"},
        "request_id": "req_1"
    });
    let (target, losses) = convert_input(ANTHROPIC, RESPONSES, &anthropic_error);
    support::responses::validate_responses_error(&target);
    assert_eq!(target["error"]["message"], "bad");
    expect_losses(&losses, &[("/request_id", LossKind::Dropped)]);

    // A failed Responses response is an error body, not a completion.
    let failed = json!({
        "id": "resp_1", "object": "response", "created_at": 1, "status": "failed", "model": "m",
        "error": {"code": "server_error", "message": "boom"}, "output": [], "usage": null
    });
    let output = convert_output_output(RESPONSES, OPENAI, &failed.to_string());
    let body = json_body(&output);
    validate_openai_error(&body);
    assert_eq!(body["error"]["message"], "boom");
    assert_eq!(body["error"]["code"], "server_error");
    // `error: null` must not be mistaken for an error envelope.
    let mut ok = rich_responses_response();
    ok["status"] = json!("completed");
    ok["incomplete_details"] = Value::Null;
    let (body, _) = responses_to_chat_response(&ok);
    assert_eq!(body["object"], "chat.completion");
}

// ---------------------------------------------------------------------------
// Regression cases
// ---------------------------------------------------------------------------

/// `Response.instructions` is documented as
/// `Union[str, List[ResponseInputItem], None]`. A non-empty list has no target
/// representation, so it must be reported like the string form instead of being
/// dropped silently.
#[test]
fn responses_array_instructions_are_reported_as_a_loss() {
    let response = json!({
        "id": "r", "object": "response", "created_at": 1, "status": "completed", "model": "m",
        "instructions": [{"type": "message", "role": "developer",
                          "content": [{"type": "input_text", "text": "be terse"}]}],
        "output": [{"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": "hi", "annotations": [], "logprobs": []}]}],
        "usage": {"input_tokens": 3, "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
                  "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 4}
    });
    for (name, target) in [
        ("Chat Completions", OPENAI),
        ("Anthropic Messages", ANTHROPIC),
    ] {
        let (_, losses) = convert_output(RESPONSES, target, &response);
        assert!(
            losses.iter().any(|loss| loss.path == "/instructions"),
            "Responses->{name}: a non-empty array `instructions` is dropped without any Loss. \
             Expected one loss at /instructions (the response-side helper reports the string form \
             as Dropped; `Response.instructions` also allows a list of input items — see \
             https://raw.githubusercontent.com/openai/openai-python/main/src/openai/types/responses/response.py). \
             Actual losses: {}",
            describe_losses(&losses)
        );
    }
}

/// Responses allows several function calls in one assistant turn followed by
/// their outputs. The calls belong to one assistant message, and every real
/// output must be preserved as the matching `tool_result`.
#[test]
fn responses_parallel_function_outputs_survive_to_anthropic() {
    let input = json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
            {"type": "function_call", "call_id": "c2", "name": "g", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "one"},
            {"type": "function_call_output", "call_id": "c2", "output": "two"}
        ]
    });
    let (message, losses) = convert_input(RESPONSES, ANTHROPIC, &input);
    let mut results = Vec::new();
    for block in message["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
    {
        if block["type"] == "tool_result" {
            results.push(block.clone());
        }
    }
    let contents: Vec<String> = results
        .iter()
        .map(|result| result["content"].to_string())
        .collect();
    assert!(
        contents.iter().any(|content| content.contains("one"))
            && contents.iter().any(|content| content.contains("two")),
        "Responses->Anthropic: a documented parallel tool-call turn lost a real tool output. \
         Expected tool_result blocks carrying \"one\" (call c1) and \"two\" (call c2), in the \
         canonical Anthropic form (each tool_use immediately followed by its tool_result). \
         Actual tool_result contents: {contents:?}. \
         Losses: {}",
        describe_losses(&losses)
    );
    assert!(
        results
            .iter()
            .all(|result| result.get("is_error").is_none()),
        "Responses->Anthropic: a real tool output was replaced by a synthetic `is_error` \
         tool_result ({results:?}); the is_error fallback must only be used when the source \
         really has no output for the call. Losses: {}",
        describe_losses(&losses)
    );
}

/// The documented defaults of `truncation` (`disabled`), `background` (`false`)
/// and an empty `include` list are no-ops. They must not be reported as
/// information losses, otherwise strict mode rejects a lossless request.
#[test]
fn responses_request_documented_defaults_are_not_losses() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "truncation": "disabled",
        "background": false,
        "include": []
    });
    let (_, losses) = convert_input(RESPONSES, OPENAI, &request);
    expect_no_losses(&losses, &["/truncation", "/background", "/include"]);
    let mut strict = options();
    strict.strict = true;
    let result = nazgul::convert_with_options(
        Direction::Input,
        RESPONSES,
        OPENAI,
        &request.to_string(),
        &strict,
    );
    assert!(
        result.is_ok(),
        "strict mode rejected a losslessly convertible request because explicit documented \
         defaults were reported as losses: {result:?}"
    );
}

/// `FunctionCallOutput.caller` and `.namespace` are documented input-item
/// fields. They have no target representation and must be reported, just like
/// the same fields on call items.
#[test]
fn responses_tool_output_caller_and_namespace_are_reported() {
    let input = json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok",
             "caller": {"type": "program", "caller_id": "prog_1"}, "namespace": "ns"}
        ]
    });
    for (name, target) in [
        ("Chat Completions", OPENAI),
        ("Anthropic Messages", ANTHROPIC),
    ] {
        let (_, losses) = convert_input(RESPONSES, target, &input);
        expect_losses(
            &losses,
            &[
                ("/input/2/caller", LossKind::Dropped),
                ("/input/2/namespace", LossKind::Dropped),
            ],
        );
        let _ = name;
    }
}

/// A `response.failed` event carries a complete failed response object whose
/// `error` is a `ResponseError` (`code`, `message`, optional `type`/`param`),
/// not an error envelope. It must be transcoded into the target's error
/// event/envelope.
#[test]
fn responses_failed_stream_event_converts_to_a_target_error() {
    use nazgul::StreamConverter;
    let stream = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[]}}\n\n",
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"sequence_number\":1,\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"failed\",\"model\":\"m\",\"output\":[],\"error\":{\"code\":\"server_error\",\"message\":\"boom\",\"param\":null,\"type\":\"server_error\"}}}\n\n"
    );
    for target in [OPENAI, ANTHROPIC] {
        let mut converter = StreamConverter::new(Direction::Output, RESPONSES, target, options())
            .expect("stream converter");
        let result = converter.push(stream.as_bytes()).and_then(|mut output| {
            output.push_str(&converter.finish()?);
            Ok(output)
        });
        let output = match result {
            Ok(output) => output,
            Err(error) => panic!(
                "Responses->{target}: a documented `response.failed` event cannot be converted: \
                 {error}. The event must be transcoded into the target's error event/envelope \
                 carrying message \"boom\" (the failed response's `error` object is the documented \
                 `ResponseError` shape {{code, message, param?, type?}})."
            ),
        };
        assert!(
            output.contains("boom"),
            "Responses->{target}: converted stream lost the error message: {output:?}"
        );
    }
}

/// Responses `output_text.logprobs` and Chat `choices[0].logprobs.content`
/// carry the same documented structure (`token`, `logprob`, `bytes`,
/// `top_logprobs`). OpenAI targets must preserve it; Anthropic targets must
/// report a target-specific loss.
#[test]
fn logprobs_are_not_dropped_with_an_anthropic_only_loss() {
    let responses = json!({
        "id": "r", "object": "response", "created_at": 1, "status": "completed", "model": "m", "error": null,
        "output": [{"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": "hi", "annotations": [],
                "logprobs": [{"token": "hi", "logprob": -0.5, "bytes": [104, 105],
                              "top_logprobs": [{"token": "hi", "logprob": -0.5, "bytes": [104, 105]}]}]}]}],
        "usage": {"input_tokens": 1, "input_tokens_details": {"cached_tokens": 0},
                  "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 2}
    });
    let (chat, losses) = convert_output(RESPONSES, OPENAI, &responses);
    let preserved = chat["choices"][0]["logprobs"]["content"][0]["token"] == "hi";
    assert!(
        preserved
            || losses.iter().any(|loss| {
                loss.path.contains("logprobs") && !loss.description.contains("Anthropic")
            }),
        "Responses->Chat: `output_text.logprobs` ({}) is structurally identical to Chat \
         `choices[0].logprobs.content` and should be preserved, or at least reported with a \
         loss that names the actual target. Actual Chat choice logprobs: {}; losses: {}",
        "the documented token/logprob/bytes/top_logprobs data",
        chat["choices"][0]["logprobs"],
        describe_losses(&losses)
    );

    let chat_completion = json!({
        "id": "chatcmpl-1", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "finish_reason": "stop",
            "logprobs": {"content": [{"token": "hi", "logprob": -0.5, "bytes": [104, 105],
                                      "top_logprobs": [{"token": "hi", "logprob": -0.5, "bytes": [104, 105]}]}]},
            "message": {"role": "assistant", "content": "hi"}}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    let (response, losses) = convert_output(OPENAI, RESPONSES, &chat_completion);
    let preserved = response["output"][0]["content"][0]["logprobs"]
        .as_array()
        .is_some_and(|logprobs| !logprobs.is_empty());
    assert!(
        preserved
            || losses.iter().any(|loss| {
                loss.path.contains("logprobs") && !loss.description.contains("Anthropic")
            }),
        "Chat->Responses: `choices[0].logprobs` should map to `output_text.logprobs`, or at \
         least be reported with a loss naming the actual target. Actual output content: {}; \
         losses: {}",
        response["output"][0]["content"][0],
        describe_losses(&losses)
    );
}
