//! Independent wire-format validators for the OpenAI Responses API.
//!
//! They validate the subset of `POST /responses` request objects, `response`
//! objects and streaming events that nazgul emits. Unknown keys, wrong types and
//! malformed event sequences fail the test.

use serde_json::{Map, Value};

use super::{array, boolean, integer, keys, number, object, one_of, parse_sse, string};

const MESSAGE_ROLES: &[&str] = &["user", "assistant", "system", "developer"];
const ITEM_STATUSES: &[&str] = &["in_progress", "completed", "incomplete"];
const RESPONSE_STATUSES: &[&str] = &[
    "completed",
    "failed",
    "in_progress",
    "cancelled",
    "queued",
    "incomplete",
];

fn validate_input_content(value: &Value, path: &str) {
    let part = object(value, path);
    match one_of(
        &part["type"],
        &["input_text", "input_image", "input_file", "input_audio"],
        path,
    )
    .as_str()
    {
        "input_text" => {
            keys(
                part,
                &["type", "text", "prompt_cache_breakpoint"],
                &["type", "text"],
                path,
            );
            string(&part["text"], &format!("{path}/text"));
            validate_cache_breakpoint(part, path);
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
                &["type"],
                path,
            );
            assert!(
                part.get("image_url").is_some() || part.get("file_id").is_some(),
                "{path}: input_image needs image_url or file_id"
            );
            if let Some(value) = part.get("image_url").filter(|value| !value.is_null()) {
                string(value, &format!("{path}/image_url"));
            }
            if let Some(value) = part.get("file_id").filter(|value| !value.is_null()) {
                string(value, &format!("{path}/file_id"));
            }
            if let Some(value) = part.get("detail").filter(|value| !value.is_null()) {
                one_of(
                    value,
                    &["auto", "low", "high", "original"],
                    &format!("{path}/detail"),
                );
            }
            validate_cache_breakpoint(part, path);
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
            assert!(
                part.get("file_id").is_some()
                    || part.get("file_data").is_some()
                    || part.get("file_url").is_some(),
                "{path}: input_file needs file_id, file_data or file_url"
            );
            for key in ["file_id", "filename", "file_data", "file_url"] {
                if let Some(value) = part.get(key).filter(|value| !value.is_null()) {
                    string(value, &format!("{path}/{key}"));
                }
            }
            validate_cache_breakpoint(part, path);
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
            one_of(
                &audio["format"],
                &["mp3", "wav"],
                &format!("{path}/input_audio/format"),
            );
        }
        _ => unreachable!(),
    }
}

fn validate_message_content(value: &Value, path: &str) {
    if let Some(text) = value.as_str() {
        let _ = text;
        return;
    }
    for (index, part) in array(value, path).iter().enumerate() {
        validate_input_content(part, &format!("{path}/{index}"));
    }
}

fn validate_cache_breakpoint(part: &Map<String, Value>, path: &str) {
    let Some(value) = part
        .get("prompt_cache_breakpoint")
        .filter(|value| !value.is_null())
    else {
        return;
    };
    let breakpoint = object(value, &format!("{path}/prompt_cache_breakpoint"));
    keys(
        breakpoint,
        &["mode", "ttl"],
        &["mode"],
        &format!("{path}/prompt_cache_breakpoint"),
    );
    one_of(
        &breakpoint["mode"],
        &["explicit"],
        &format!("{path}/prompt_cache_breakpoint/mode"),
    );
    if let Some(ttl) = breakpoint.get("ttl").filter(|value| !value.is_null()) {
        one_of(
            ttl,
            &["30m", "12h"],
            &format!("{path}/prompt_cache_breakpoint/ttl"),
        );
    }
}

fn validate_tool(value: &Value, path: &str) {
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
                &["type", "name"],
                path,
            );
            string(&tool["name"], &format!("{path}/name"));
            if let Some(parameters) = tool.get("parameters").filter(|value| !value.is_null()) {
                object(parameters, &format!("{path}/parameters"));
            }
            if let Some(strict) = tool.get("strict").filter(|value| !value.is_null()) {
                boolean(strict, &format!("{path}/strict"));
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
            if let Some(format) = tool.get("format").filter(|value| !value.is_null()) {
                object(format, &format!("{path}/format"));
            }
        }
        _ => unreachable!(),
    }
}

fn validate_tool_choice(value: &Value, path: &str) {
    if value.is_string() {
        one_of(value, &["none", "auto", "required"], path);
        return;
    }
    let choice = object(value, path);
    let kind = one_of(
        &choice["type"],
        &["function", "custom"],
        &format!("{path}/type"),
    );
    keys(choice, &["type", "name"], &["type", "name"], path);
    let _ = kind;
    string(&choice["name"], &format!("{path}/name"));
}

pub fn validate_responses_request(value: &Value) {
    let map = object(value, "request");
    keys(
        map,
        &[
            "model",
            "input",
            "instructions",
            "max_output_tokens",
            "temperature",
            "top_p",
            "stream",
            "stream_options",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "reasoning",
            "text",
            "metadata",
            "user",
            "safety_identifier",
            "prompt_cache_key",
            "prompt_cache_options",
            "service_tier",
            "store",
            "top_logprobs",
            "include",
        ],
        &["model", "input"],
        "request",
    );
    string(&map["model"], "request/model");
    if let Some(instructions) = map.get("instructions").filter(|value| !value.is_null()) {
        string(instructions, "request/instructions");
    }
    match &map["input"] {
        Value::String(_) => {}
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                validate_input_item(item, &format!("request/input/{index}"));
            }
        }
        other => panic!("request/input: expected string or array, found {other:?}"),
    }
    if let Some(max) = map
        .get("max_output_tokens")
        .filter(|value| !value.is_null())
    {
        integer(max, "request/max_output_tokens");
    }
    if let Some(temperature) = map.get("temperature").filter(|value| !value.is_null()) {
        let value = number(temperature, "request/temperature");
        assert!(
            (0.0..=2.0).contains(&value),
            "request/temperature out of range"
        );
    }
    if let Some(top_p) = map.get("top_p").filter(|value| !value.is_null()) {
        let value = number(top_p, "request/top_p");
        assert!((0.0..=1.0).contains(&value), "request/top_p out of range");
    }
    if let Some(stream) = map.get("stream").filter(|value| !value.is_null()) {
        boolean(stream, "request/stream");
    }
    if let Some(options) = map.get("stream_options").filter(|value| !value.is_null()) {
        let options = object(options, "request/stream_options");
        keys(
            options,
            &["include_obfuscation"],
            &[],
            "request/stream_options",
        );
    }
    if let Some(tools) = map.get("tools").filter(|value| !value.is_null()) {
        for (index, tool) in array(tools, "request/tools").iter().enumerate() {
            validate_tool(tool, &format!("request/tools/{index}"));
        }
    }
    if let Some(choice) = map.get("tool_choice").filter(|value| !value.is_null()) {
        validate_tool_choice(choice, "request/tool_choice");
    }
    if let Some(parallel) = map
        .get("parallel_tool_calls")
        .filter(|value| !value.is_null())
    {
        boolean(parallel, "request/parallel_tool_calls");
    }
    if let Some(reasoning) = map.get("reasoning").filter(|value| !value.is_null()) {
        let reasoning = object(reasoning, "request/reasoning");
        keys(reasoning, &["effort", "summary"], &[], "request/reasoning");
        if let Some(effort) = reasoning.get("effort").filter(|value| !value.is_null()) {
            one_of(
                effort,
                &["none", "minimal", "low", "medium", "high", "xhigh", "max"],
                "request/reasoning/effort",
            );
        }
        if let Some(summary) = reasoning.get("summary").filter(|value| !value.is_null()) {
            one_of(
                summary,
                &["auto", "concise", "detailed"],
                "request/reasoning/summary",
            );
        }
    }
    if let Some(text) = map.get("text").filter(|value| !value.is_null()) {
        let text = object(text, "request/text");
        keys(text, &["format", "verbosity"], &[], "request/text");
        if let Some(verbosity) = text.get("verbosity").filter(|value| !value.is_null()) {
            one_of(
                verbosity,
                &["low", "medium", "high"],
                "request/text/verbosity",
            );
        }
        if let Some(format) = text.get("format").filter(|value| !value.is_null()) {
            let format = object(format, "request/text/format");
            let kind = one_of(
                &format["type"],
                &["text", "json_object", "json_schema"],
                "request/text/format/type",
            );
            if kind == "json_schema" {
                // Unlike Chat Completions, the Responses API treats
                // `text.format.name` as optional.
                keys(
                    format,
                    &["type", "name", "description", "schema", "strict"],
                    &["type", "schema"],
                    "request/text/format",
                );
                if let Some(name) = format.get("name") {
                    string(name, "request/text/format/name");
                }
                object(&format["schema"], "request/text/format/schema");
            } else {
                keys(format, &["type"], &["type"], "request/text/format");
            }
        }
    }
    if let Some(metadata) = map.get("metadata").filter(|value| !value.is_null()) {
        let metadata = object(metadata, "request/metadata");
        for (key, value) in metadata {
            string(value, &format!("request/metadata/{key}"));
        }
    }
    for key in ["user", "safety_identifier", "prompt_cache_key"] {
        if let Some(value) = map.get(key).filter(|value| !value.is_null()) {
            string(value, &format!("request/{key}"));
        }
    }
    if let Some(options) = map
        .get("prompt_cache_options")
        .filter(|value| !value.is_null())
    {
        let options = object(options, "request/prompt_cache_options");
        keys(
            options,
            &["mode", "ttl"],
            &["mode"],
            "request/prompt_cache_options",
        );
        one_of(
            &options["mode"],
            &["implicit"],
            "request/prompt_cache_options/mode",
        );
        if let Some(ttl) = options.get("ttl").filter(|value| !value.is_null()) {
            one_of(ttl, &["30m", "12h"], "request/prompt_cache_options/ttl");
        }
    }
    if let Some(tier) = map.get("service_tier").filter(|value| !value.is_null()) {
        one_of(
            tier,
            &[
                "auto",
                "default",
                "flex",
                "scale",
                "priority",
                "fast",
                "ultrafast",
            ],
            "request/service_tier",
        );
    }
    if let Some(store) = map.get("store").filter(|value| !value.is_null()) {
        boolean(store, "request/store");
    }
}

fn validate_input_item(value: &Value, path: &str) {
    let item = object(value, path);
    let Some(kind) = item.get("type") else {
        // EasyInputMessage.
        validate_easy_message(item, path);
        return;
    };
    let kind = one_of(
        kind,
        &[
            "message",
            "function_call",
            "function_call_output",
            "custom_tool_call",
            "custom_tool_call_output",
            "reasoning",
        ],
        &format!("{path}/type"),
    );
    match kind.as_str() {
        "message" => {
            keys(
                item,
                &["type", "role", "content", "status", "id"],
                &["type", "role", "content"],
                path,
            );
            one_of(
                &item["role"],
                &["user", "system", "developer"],
                &format!("{path}/role"),
            );
            validate_message_content(&item["content"], &format!("{path}/content"));
        }
        "function_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "arguments", "status"],
                &["type", "call_id", "name", "arguments"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["arguments"], &format!("{path}/arguments"));
        }
        "custom_tool_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "input", "status"],
                &["type", "call_id", "name", "input"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["input"], &format!("{path}/input"));
        }
        "function_call_output" | "custom_tool_call_output" => {
            keys(
                item,
                &["type", "id", "call_id", "output", "status"],
                &["type", "call_id", "output"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            match &item["output"] {
                Value::String(_) => {}
                Value::Array(parts) => {
                    for (index, part) in parts.iter().enumerate() {
                        validate_input_content(part, &format!("{path}/output/{index}"));
                    }
                }
                other => panic!("{path}/output: expected string or array, found {other:?}"),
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
                &["type", "id", "summary"],
                path,
            );
            string(&item["id"], &format!("{path}/id"));
            for (index, part) in array(&item["summary"], &format!("{path}/summary"))
                .iter()
                .enumerate()
            {
                let part = object(part, &format!("{path}/summary/{index}"));
                keys(
                    part,
                    &["type", "text"],
                    &["type", "text"],
                    &format!("{path}/summary/{index}"),
                );
                one_of(
                    &part["type"],
                    &["summary_text"],
                    &format!("{path}/summary/{index}/type"),
                );
                string(&part["text"], &format!("{path}/summary/{index}/text"));
            }
            if let Some(content) = item.get("content").filter(|value| !value.is_null()) {
                for (index, part) in array(content, &format!("{path}/content"))
                    .iter()
                    .enumerate()
                {
                    let part = object(part, &format!("{path}/content/{index}"));
                    keys(
                        part,
                        &["type", "text"],
                        &["type", "text"],
                        &format!("{path}/content/{index}"),
                    );
                    one_of(
                        &part["type"],
                        &["reasoning_text"],
                        &format!("{path}/content/{index}/type"),
                    );
                    string(&part["text"], &format!("{path}/content/{index}/text"));
                }
            }
            if let Some(encrypted) = item
                .get("encrypted_content")
                .filter(|value| !value.is_null())
            {
                string(encrypted, &format!("{path}/encrypted_content"));
            }
        }
        _ => unreachable!(),
    }
}

fn validate_easy_message(item: &Map<String, Value>, path: &str) {
    keys(item, &["role", "content"], &["role", "content"], path);
    one_of(&item["role"], MESSAGE_ROLES, &format!("{path}/role"));
    validate_message_content(&item["content"], &format!("{path}/content"));
}

pub fn validate_responses_response(value: &Value) {
    let map = object(value, "response");
    keys(
        map,
        &[
            "id",
            "object",
            "created_at",
            "status",
            "error",
            "incomplete_details",
            "instructions",
            "max_output_tokens",
            "model",
            "output",
            "parallel_tool_calls",
            "metadata",
            "tool_choice",
            "tools",
            "temperature",
            "top_p",
            "truncation",
            "usage",
            "access_programs",
            "service_tier",
        ],
        &[
            "id",
            "object",
            "created_at",
            "status",
            "error",
            "incomplete_details",
            "instructions",
            "model",
            "output",
            "parallel_tool_calls",
            "metadata",
            "tool_choice",
            "tools",
            "temperature",
            "top_p",
        ],
        "response",
    );
    string(&map["id"], "response/id");
    assert_eq!(map["object"], "response");
    integer(&map["created_at"], "response/created_at");
    one_of(&map["status"], RESPONSE_STATUSES, "response/status");
    if map["status"] == "failed" {
        let error = object(&map["error"], "response/error");
        string(&error["message"], "response/error/message");
        for field in ["code", "type", "param"] {
            if let Some(value) = error.get(field).filter(|value| !value.is_null()) {
                string(value, &format!("response/error/{field}"));
            }
        }
    } else {
        assert!(map["error"].is_null(), "response/error must be null");
    }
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
        one_of(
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
    string(&map["model"], "response/model");
    boolean(&map["parallel_tool_calls"], "response/parallel_tool_calls");
    object(&map["metadata"], "response/metadata");
    if let Some(tier) = map.get("service_tier").filter(|value| !value.is_null()) {
        one_of(
            tier,
            &[
                "auto",
                "default",
                "flex",
                "scale",
                "priority",
                "fast",
                "ultrafast",
            ],
            "response/service_tier",
        );
    }
    for (index, item) in array(&map["output"], "response/output").iter().enumerate() {
        validate_output_item(item, &format!("response/output/{index}"));
    }
    if let Some(usage) = map.get("usage").filter(|value| !value.is_null()) {
        validate_responses_usage(usage, "response/usage");
    }
}

fn validate_output_item(value: &Value, path: &str) {
    let item = object(value, path);
    let kind = one_of(
        &item["type"],
        &[
            "message",
            "reasoning",
            "function_call",
            "custom_tool_call",
            "function_call_output",
        ],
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
            assert_eq!(item["role"], "assistant");
            one_of(&item["status"], ITEM_STATUSES, &format!("{path}/status"));
            for (index, part) in array(&item["content"], &format!("{path}/content"))
                .iter()
                .enumerate()
            {
                let part = object(part, &format!("{path}/content/{index}"));
                let kind = one_of(
                    &part["type"],
                    &["output_text", "refusal"],
                    &format!("{path}/content/{index}/type"),
                );
                match kind.as_str() {
                    "output_text" => {
                        keys(
                            part,
                            &["type", "text", "annotations", "logprobs"],
                            &["type", "text", "annotations", "logprobs"],
                            &format!("{path}/content/{index}"),
                        );
                        string(&part["text"], &format!("{path}/content/{index}/text"));
                        array(
                            &part["annotations"],
                            &format!("{path}/content/{index}/annotations"),
                        );
                        array(
                            &part["logprobs"],
                            &format!("{path}/content/{index}/logprobs"),
                        );
                    }
                    "refusal" => {
                        keys(
                            part,
                            &["type", "refusal"],
                            &["type", "refusal"],
                            &format!("{path}/content/{index}"),
                        );
                        string(&part["refusal"], &format!("{path}/content/{index}/refusal"));
                    }
                    _ => unreachable!(),
                }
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
                &["type", "id", "summary"],
                path,
            );
            string(&item["id"], &format!("{path}/id"));
            array(&item["summary"], &format!("{path}/summary"));
            if let Some(content) = item.get("content").filter(|value| !value.is_null()) {
                array(content, &format!("{path}/content"));
            }
            if let Some(encrypted) = item
                .get("encrypted_content")
                .filter(|value| !value.is_null())
            {
                string(encrypted, &format!("{path}/encrypted_content"));
            }
        }
        "function_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "arguments", "status"],
                &["type", "call_id", "name", "arguments"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["arguments"], &format!("{path}/arguments"));
        }
        "custom_tool_call" => {
            keys(
                item,
                &["type", "id", "call_id", "name", "input", "status"],
                &["type", "call_id", "name", "input"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            string(&item["name"], &format!("{path}/name"));
            string(&item["input"], &format!("{path}/input"));
        }
        "function_call_output" => {
            keys(
                item,
                &["type", "id", "call_id", "output"],
                &["type", "call_id", "output"],
                path,
            );
            string(&item["call_id"], &format!("{path}/call_id"));
            match &item["output"] {
                Value::String(_) => {}
                Value::Array(parts) => {
                    for (index, part) in parts.iter().enumerate() {
                        validate_input_content(part, &format!("{path}/output/{index}"));
                    }
                }
                other => panic!("{path}/output: expected string or array, found {other:?}"),
            }
        }
        _ => unreachable!(),
    }
}

pub fn validate_responses_usage(value: &Value, path: &str) {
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
    if let Some(details) = input
        .get("cache_write_tokens_details")
        .filter(|value| !value.is_null())
    {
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

pub fn validate_responses_error(value: &Value) {
    let map = object(value, "error");
    keys(map, &["error"], &["error"], "error");
    let error = object(&map["error"], "error/error");
    keys(
        error,
        &["type", "message", "param", "code", "misalignment"],
        &["type", "message", "param", "code"],
        "error/error",
    );
    string(&error["type"], "error/error/type");
    string(&error["message"], "error/error/message");
    for key in ["param", "code"] {
        if !error[key].is_null() {
            string(&error[key], &format!("error/error/{key}"));
        }
    }
}

/// Validate a Responses SSE stream. Returns the parsed frames.
pub fn validate_responses_stream(text: &str) -> Vec<(Option<String>, Value)> {
    let frames: Vec<(Option<String>, Value)> = parse_sse(text)
        .into_iter()
        .map(|frame| {
            let value = serde_json::from_str(&frame.data).unwrap_or_else(|error| {
                panic!("frame data is not JSON: {error}: {:?}", frame.data)
            });
            (frame.event, value)
        })
        .collect();
    let mut last_sequence = None;
    let mut added_items: Vec<(u64, String)> = Vec::new();
    let mut done_items: Vec<u64> = Vec::new();
    let mut terminal = None;
    for (index, (event, data)) in frames.iter().enumerate() {
        let event = event
            .as_deref()
            .unwrap_or_else(|| panic!("frame {index}: Responses events must carry `event:`"));
        assert_eq!(
            data["type"], event,
            "frame {index}: event name and data type differ"
        );
        let sequence = integer(
            &data["sequence_number"],
            &format!("frame {index}/sequence_number"),
        );
        if let Some(last) = last_sequence {
            assert_eq!(
                sequence,
                last + 1,
                "frame {index}: sequence_number must increase by one"
            );
        }
        last_sequence = Some(sequence);
        match event {
            "response.created" | "response.in_progress" => {
                validate_responses_response(&data["response"]);
            }
            "response.output_item.added" => {
                let output_index = integer(
                    &data["output_index"],
                    &format!("frame {index}/output_index"),
                ) as u64;
                let item = object(&data["item"], &format!("frame {index}/item"));
                let item_type = string(&item["type"], &format!("frame {index}/item/type"));
                if item_type == "message" {
                    assert_eq!(
                        item["content"].as_array().map(Vec::len),
                        Some(0),
                        "frame {index}: added message content must be empty"
                    );
                }
                added_items.push((output_index, item_type.to_owned()));
            }
            "response.output_item.done" => {
                let output_index = integer(
                    &data["output_index"],
                    &format!("frame {index}/output_index"),
                ) as u64;
                let item = object(&data["item"], &format!("frame {index}/item"));
                let item_type = string(&item["type"], &format!("frame {index}/item/type"));
                assert!(
                    added_items
                        .iter()
                        .any(|(added_index, added_type)| *added_index == output_index
                            && added_type == item_type),
                    "frame {index}: done item was never added"
                );
                done_items.push(output_index);
            }
            "response.content_part.added" | "response.content_part.done" => {
                let output_index = integer(
                    &data["output_index"],
                    &format!("frame {index}/output_index"),
                ) as u64;
                let item_id = string(&data["item_id"], &format!("frame {index}/item_id"));
                let part = object(&data["part"], &format!("frame {index}/part"));
                let part_type = one_of(
                    &part["type"],
                    &["output_text", "refusal", "reasoning_text"],
                    &format!("frame {index}/part/type"),
                );
                let expected_item = if part_type == "reasoning_text" {
                    "reasoning"
                } else {
                    "message"
                };
                assert!(
                    added_items.iter().any(|(added_index, added_type)| {
                        *added_index == output_index && added_type == expected_item
                    }),
                    "frame {index}: content part for item {item_id} without an added {expected_item} item"
                );
                integer(
                    &data["content_index"],
                    &format!("frame {index}/content_index"),
                );
                match part_type.as_str() {
                    "output_text" => {
                        keys(
                            part,
                            &["type", "text", "annotations", "logprobs"],
                            &["type", "text", "annotations", "logprobs"],
                            &format!("frame {index}/part"),
                        );
                        string(&part["text"], &format!("frame {index}/part/text"));
                    }
                    "refusal" => {
                        keys(
                            part,
                            &["type", "refusal"],
                            &["type", "refusal"],
                            &format!("frame {index}/part"),
                        );
                        string(&part["refusal"], &format!("frame {index}/part/refusal"));
                    }
                    "reasoning_text" => {
                        keys(
                            part,
                            &["type", "text"],
                            &["type", "text"],
                            &format!("frame {index}/part"),
                        );
                        string(&part["text"], &format!("frame {index}/part/text"));
                    }
                    _ => unreachable!(),
                }
            }
            "response.output_text.delta"
            | "response.refusal.delta"
            | "response.reasoning_text.delta" => {
                let output_index = integer(
                    &data["output_index"],
                    &format!("frame {index}/output_index"),
                ) as u64;
                assert!(
                    added_items
                        .iter()
                        .any(|(added_index, _)| *added_index == output_index),
                    "frame {index}: delta for an item that was not added"
                );
                string(&data["item_id"], &format!("frame {index}/item_id"));
                string(&data["delta"], &format!("frame {index}/delta"));
            }
            "response.output_text.done" | "response.reasoning_text.done" => {
                string(&data["text"], &format!("frame {index}/text"));
            }
            "response.refusal.done" => {
                string(&data["refusal"], &format!("frame {index}/refusal"));
            }
            "response.function_call_arguments.delta" => {
                string(&data["delta"], &format!("frame {index}/delta"));
            }
            "response.function_call_arguments.done" => {
                string(&data["arguments"], &format!("frame {index}/arguments"));
            }
            "response.custom_tool_call_input.delta" => {
                string(&data["delta"], &format!("frame {index}/delta"));
            }
            "response.custom_tool_call_input.done" => {
                string(&data["input"], &format!("frame {index}/input"));
            }
            "response.reasoning_summary_part.added" | "response.reasoning_summary_part.done" => {}
            "response.completed" | "response.incomplete" => {
                validate_responses_response(&data["response"]);
                terminal = Some(event.to_owned());
            }
            "response.failed" => {
                validate_responses_response(&data["response"]);
                terminal = Some(event.to_owned());
            }
            "error" => {
                string(&data["message"], &format!("frame {index}/message"));
                terminal = Some(event.to_owned());
            }
            other => panic!("frame {index}: unexpected Responses event {other:?}"),
        }
    }
    if let Some(terminal) = terminal.as_deref() {
        assert!(
            matches!(
                terminal,
                "response.completed" | "response.incomplete" | "response.failed" | "error"
            ),
            "unexpected terminal event"
        );
    }
    // Every added item must be finished before the terminal event.
    for (index, item_type) in &added_items {
        if !matches!(
            item_type.as_str(),
            "message" | "reasoning" | "function_call" | "custom_tool_call"
        ) {
            continue;
        }
        assert!(
            done_items.contains(index),
            "output item {index} ({item_type}) was added but never done"
        );
    }
    frames
}
