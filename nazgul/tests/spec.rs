mod support;

use nazgul::{ConversionOptions, Direction, Format, LossKind, ThinkingField, convert_with_options};
use serde_json::{Value, json};
use support::{
    convert_input_output as input, convert_output_output as output, json_body as body, loss_paths,
};

fn openai_response(finish_reason: &str) -> String {
    let message = if matches!(finish_reason, "tool_calls" | "function_call") {
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "call_1",
                "type": "function",
                "function": {"name": "f", "arguments": "{}"}
            }]
        })
    } else {
        json!({"role": "assistant", "content": "text"})
    };
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason,
            "logprobs": null
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    })
    .to_string()
}

fn anthropic_response(stop_reason: &str) -> String {
    let content = if stop_reason == "tool_use" {
        json!([{"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}])
    } else {
        json!([{"type": "text", "text": "text"}])
    };
    json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    })
    .to_string()
}

#[test]
fn system_and_developer_messages_keep_positions() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "system", "content": "sys"},
            {"role": "developer", "content": [{"type": "text", "text": "dev"}]},
            {"role": "user", "content": "hello"},
            {"role": "system", "content": "mid"}
        ]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    assert!(loss_paths(&result.losses).contains(&"/messages/1/role"));
    let anthropic = body(&result);
    assert_eq!(anthropic["system"][0]["text"], "sys");
    assert_eq!(anthropic["system"][1]["text"], "dev");
    assert_eq!(anthropic["messages"][0]["role"], "user");
    assert_eq!(anthropic["messages"][1]["role"], "system");
    assert_eq!(anthropic["messages"][1]["content"][0]["text"], "mid");

    let back = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &result.body,
    );
    let openai = body(&back);
    assert_eq!(openai["messages"][0]["role"], "system");
    assert_eq!(openai["messages"][0]["content"][1]["text"], "dev");
    assert_eq!(openai["messages"][2]["role"], "system");
    assert_eq!(openai["messages"][2]["content"], "mid");
}

#[test]
fn names_and_audio_report_losses_and_keep_messages_valid() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "user", "name": "bob", "content": [{"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}]}
        ]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["messages"][0]["content"][0]["type"], "text");
    assert_eq!(anthropic["messages"][0]["content"][0]["text"], " ");
    assert!(loss_paths(&result.losses).contains(&"/messages/0/content/0/input_audio"));
    assert!(loss_paths(&result.losses).contains(&"/messages/0/name"));
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized)
    );
    assert!(anthropic["messages"][0].get("name").is_none());
}

#[test]
fn legacy_functions_and_function_role_map_to_tools() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "functions": [{"name": "f", "description": "d", "parameters": {"type": "object"}}],
        "function_call": {"name": "f"},
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "function_call": {"name": "f", "arguments": "{\"x\":1}"}},
            {"role": "function", "name": "f", "content": "ok"}
        ]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["tools"][0]["name"], "f");
    assert_eq!(anthropic["tool_choice"]["type"], "tool");
    assert_eq!(anthropic["messages"][1]["content"][0]["type"], "tool_use");
    let id = anthropic["messages"][1]["content"][0]["id"]
        .as_str()
        .unwrap();
    assert_eq!(
        anthropic["messages"][2]["content"][0]["type"],
        "tool_result"
    );
    assert_eq!(anthropic["messages"][2]["content"][0]["tool_use_id"], id);
    let paths = loss_paths(&result.losses);
    for path in [
        "/functions",
        "/function_call",
        "/messages/1/function_call",
        "/messages/2",
    ] {
        assert!(paths.contains(&path), "missing {path}: {:?}", paths);
    }

    let back = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &result.body,
    );
    let openai = body(&back);
    assert_eq!(openai["tools"][0]["function"]["name"], "f");
    assert_eq!(openai["messages"][1]["tool_calls"][0]["id"], id);
    assert_eq!(openai["messages"][2]["role"], "tool");
    assert_eq!(openai["messages"][2]["tool_call_id"], id);
}

#[test]
fn custom_and_allowed_tools_are_reported() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{"type": "custom", "custom": {"name": "grammar", "format": {"type": "text"}}}],
        "tool_choice": {"type": "allowed_tools", "allowed_tools": {"mode": "auto", "tools": []}}
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["tools"][0]["name"], "grammar");
    assert_eq!(
        anthropic["tools"][0]["input_schema"],
        json!({
            "type": "object",
            "properties": {"input": {"type": "string"}},
            "required": ["input"]
        })
    );
    assert_eq!(anthropic["tool_choice"]["type"], "auto");
    assert!(loss_paths(&result.losses).contains(&"/tools/0"));
    assert!(loss_paths(&result.losses).contains(&"/tools/0/custom/format"));
    assert!(loss_paths(&result.losses).contains(&"/tool_choice"));
}

#[test]
fn response_refusal_annotations_and_audio_are_reported() {
    let response = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "text",
                "refusal": "no",
                "annotations": [{"type": "url_citation", "url_citation": {"url": "https://e", "title": "t", "start_index": 0, "end_index": 1}}],
                "audio": {"id": "a", "expires_at": 2, "data": "AAAA", "transcript": "tr"}
            },
            "finish_reason": "stop",
            "logprobs": null
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    })
    .to_string();
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        &response,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["content"][0]["text"], "text");
    assert_eq!(anthropic["content"][1]["text"], "no");
    assert!(loss_paths(&result.losses).contains(&"/choices/0/message/annotations"));
    assert!(loss_paths(&result.losses).contains(&"/choices/0/message/audio"));
    assert!(loss_paths(&result.losses).contains(&"/choices/0/message/refusal"));
}

#[test]
fn stop_reason_matrix() {
    let openai_cases = [
        ("stop", "end_turn"),
        ("length", "max_tokens"),
        ("tool_calls", "tool_use"),
        ("function_call", "tool_use"),
        ("content_filter", "refusal"),
    ];
    for (finish, expected) in openai_cases {
        let result = output(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            &openai_response(finish),
        );
        assert_eq!(body(&result)["stop_reason"], expected, "finish {finish}");
    }

    let anthropic_cases = [
        ("end_turn", "stop"),
        ("max_tokens", "length"),
        ("stop_sequence", "stop"),
        ("tool_use", "tool_calls"),
        ("pause_turn", "stop"),
        ("refusal", "content_filter"),
        ("model_context_window_exceeded", "length"),
    ];
    for (stop, expected) in anthropic_cases {
        let result = output(
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            &anthropic_response(stop),
        );
        assert_eq!(
            body(&result)["choices"][0]["finish_reason"],
            expected,
            "stop {stop}"
        );
    }
}

#[test]
fn usage_matrix() {
    let openai = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop", "logprobs": null}],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "total_tokens": 120,
            "prompt_tokens_details": {"cached_tokens": 30, "cache_write_tokens": 10, "audio_tokens": 2},
            "completion_tokens_details": {"reasoning_tokens": 5, "audio_tokens": 1, "accepted_prediction_tokens": 3, "rejected_prediction_tokens": 4}
        }
    })
    .to_string();
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        &openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["usage"]["input_tokens"], 60);
    assert_eq!(anthropic["usage"]["cache_read_input_tokens"], 30);
    assert_eq!(anthropic["usage"]["cache_creation_input_tokens"], 10);
    assert_eq!(anthropic["usage"]["output_tokens"], 20);
    assert_eq!(
        anthropic["usage"]["output_tokens_details"]["thinking_tokens"],
        5
    );
    assert!(loss_paths(&result.losses).contains(&"/usage/prompt_tokens_details/audio_tokens"));
    assert!(loss_paths(&result.losses).contains(&"/usage/completion_tokens_details/audio_tokens"));
    assert!(
        loss_paths(&result.losses)
            .contains(&"/usage/completion_tokens_details/accepted_prediction_tokens")
    );
    assert!(
        loss_paths(&result.losses)
            .contains(&"/usage/completion_tokens_details/rejected_prediction_tokens")
    );

    let anthropic = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "text", "text": "x"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {
            "input_tokens": 60,
            "output_tokens": 20,
            "cache_read_input_tokens": 30,
            "cache_creation_input_tokens": 10,
            "cache_creation": {"ephemeral_5m_input_tokens": 4, "ephemeral_1h_input_tokens": 6},
            "output_tokens_details": {"thinking_tokens": 5},
            "server_tool_use": {"web_search_requests": 2, "web_fetch_requests": 1}
        }
    })
    .to_string();
    let result = output(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &anthropic,
    );
    let openai = body(&result);
    assert_eq!(openai["usage"]["prompt_tokens"], 100);
    assert_eq!(openai["usage"]["completion_tokens"], 20);
    assert_eq!(openai["usage"]["total_tokens"], 120);
    assert_eq!(
        openai["usage"]["prompt_tokens_details"]["cached_tokens"],
        30
    );
    assert_eq!(
        openai["usage"]["prompt_tokens_details"]["cache_write_tokens"],
        10
    );
    assert_eq!(
        openai["usage"]["completion_tokens_details"]["reasoning_tokens"],
        5
    );
    assert!(loss_paths(&result.losses).contains(&"/usage/cache_creation"));
    assert!(loss_paths(&result.losses).contains(&"/usage/server_tool_use"));
}

#[test]
fn document_source_variants() {
    let anthropic = json!({
        "model": "m",
        "max_tokens": 10,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "document", "source": {"type": "url", "url": "https://e/doc.pdf"}},
                {"type": "document", "source": {"type": "file", "file_id": "file_1"}},
                {"type": "document", "title": "c", "source": {"type": "content", "content": [
                    {"type": "text", "text": "inside"}
                ]}}
            ]
        }]
    })
    .to_string();
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &anthropic,
    );
    let openai = body(&result);
    let content = openai["messages"][0]["content"].as_array().unwrap();
    assert!(
        content
            .iter()
            .any(|part| part["file"]["file_id"] == "file_1")
    );
    assert!(content.iter().any(|part| part["text"] == "inside"));
    assert!(loss_paths(&result.losses).contains(&"/messages/0/content/0/source/url"));
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Reordered)
    );

    let openai = json!({
        "model": "m",
        "max_tokens": 10,
        "messages": [{"role": "user", "content": [
            {"type": "file", "file": {"filename": "a.png", "file_id": "file_2"}}
        ]}]
    })
    .to_string();
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        &openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["messages"][0]["content"][0]["type"], "image");
    assert_eq!(
        anthropic["messages"][0]["content"][0]["source"]["file_id"],
        "file_2"
    );
}

#[test]
fn unknown_fields_are_reported_not_fatal() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "future_field": {"x": 1},
        "messages": [{"role": "user", "content": "hi", "future_message_field": true}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    assert!(loss_paths(&result.losses).contains(&"/future_field"));
    assert!(loss_paths(&result.losses).contains(&"/messages/0/future_message_field"));
    assert!(json_body_valid(&result));

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "future_field": 1,
        "messages": [{"role": "user", "content": [{"type": "future_block", "value": 1}]}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    assert!(loss_paths(&result.losses).contains(&"/future_field"));
    assert!(loss_paths(&result.losses).contains(&"/messages/0/content/0"));
    assert!(json_body_valid(&result));
}

fn json_body_valid(output: &nazgul::ConversionOutput) -> bool {
    serde_json::from_str::<Value>(&output.body).is_ok()
}

#[test]
fn service_tiers_and_metadata() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "service_tier": "priority",
        "user": "u",
        "metadata": {"user_id": "other", "trace": "t"},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["service_tier"], "auto");
    assert_eq!(anthropic["speed"], "fast");
    assert_eq!(anthropic["metadata"]["user_id"], "u");
    assert!(!loss_paths(&result.losses).contains(&"/service_tier"));
    assert!(loss_paths(&result.losses).contains(&"/metadata/user_id"));
    assert!(loss_paths(&result.losses).contains(&"/metadata/trace"));

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "service_tier": "standard_only",
        "metadata": {"user_id": "u", "extra": "x"},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    assert_eq!(openai["service_tier"], "default");
    assert_eq!(openai["user"], "u");
    assert!(!loss_paths(&result.losses).contains(&"/service_tier"));
    assert!(loss_paths(&result.losses).contains(&"/metadata/extra"));
}

#[test]
fn reasoning_effort_and_thinking_display() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "reasoning_effort": "none",
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    assert_eq!(body(&result)["thinking"]["type"], "disabled");

    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "reasoning_effort": "minimal",
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    assert_eq!(body(&result)["output_config"]["effort"], "low");
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated)
    );

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "thinking": {"type": "adaptive", "display": "summarized"},
        "output_config": {"effort": "max"},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    assert_eq!(openai["reasoning_effort"], "max");
    assert!(loss_paths(&result.losses).contains(&"/thinking/type"));
    assert!(loss_paths(&result.losses).contains(&"/thinking/display"));
}

#[test]
fn json_object_output_format() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "response_format": {"type": "json_object"},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    // Anthropic cannot express an arbitrary-key JSON object.
    assert!(
        anthropic.get("output_config").is_none()
            || anthropic["output_config"].get("format").is_none(),
        "{anthropic}"
    );
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path.ends_with("/response_format"))
    );

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    assert_eq!(body(&result)["response_format"]["type"], "json_schema");
}

#[test]
fn parallel_tool_calls_without_tool_choice() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "parallel_tool_calls": false,
        "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["tool_choice"]["type"], "auto");
    assert_eq!(anthropic["tool_choice"]["disable_parallel_tool_use"], true);

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "tools": [{"name": "f", "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "auto", "disable_parallel_tool_use": true},
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    assert_eq!(openai["parallel_tool_calls"], false);
    assert_eq!(openai["tool_choice"], "auto");
}

#[test]
fn openai_stop_sequences_are_limited_to_four() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "stop_sequences": ["a", "b", "c", "d", "e"],
        "messages": [{"role": "user", "content": "hi"}]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    assert_eq!(openai["stop"], json!(["a", "b", "c", "d"]));
    assert!(loss_paths(&result.losses).contains(&"/stop_sequences"));
}

#[test]
fn assistant_cache_breakpoints_are_preserved() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 100,
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "a", "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "30m"}},
                {"type": "text", "text": "b"}
            ]}
        ]
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["messages"][1]["content"][0]["text"], "a");
    assert_eq!(
        anthropic["messages"][1]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(
        anthropic["messages"][1]["content"][0]["cache_control"]["ttl"],
        "1h"
    );
    let back = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &result.body,
    );
    let openai = body(&back);
    assert_eq!(openai["messages"][1]["content"][0]["text"], "a");
    assert_eq!(
        openai["messages"][1]["content"][0]["prompt_cache_breakpoint"]["ttl"],
        "12h"
    );
}

#[test]
fn unsupported_openai_request_fields_are_all_reported() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{"role": "user", "content": "hi"}],
        "n": 2,
        "logprobs": true,
        "top_logprobs": 3,
        "logit_bias": {"1": 1},
        "frequency_penalty": 0.5,
        "presence_penalty": 0.5,
        "seed": 1,
        "store": true,
        "prediction": {"type": "content", "content": "x"},
        "audio": {"voice": "alloy", "format": "wav"},
        "modalities": ["text", "audio"],
        "verbosity": "high",
        "web_search_options": {},
        "safety_identifier": "s",
        "prompt_cache_key": "k",
        "stream_options": {"include_usage": true, "include_obfuscation": true}
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let paths = loss_paths(&result.losses);
    for path in [
        "/n",
        "/logprobs",
        "/top_logprobs",
        "/logit_bias",
        "/frequency_penalty",
        "/presence_penalty",
        "/seed",
        "/store",
        "/prediction",
        "/audio",
        "/modalities",
        "/verbosity",
        "/safety_identifier",
        "/prompt_cache_key",
        "/stream_options/include_obfuscation",
    ] {
        assert!(paths.contains(&path), "missing {path}: {:?}", paths);
    }
    assert!(!paths.contains(&"/stream_options"));
}

#[test]
fn unsupported_anthropic_request_fields_are_reported() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{"role": "user", "content": "hi"}],
        "top_k": 5,
        "tools": [{
            "name": "f",
            "input_schema": {"type": "object"},
            "cache_control": {"type": "ephemeral"},
            "allowed_callers": ["direct"],
            "defer_loading": true,
            "eager_input_streaming": true,
            "input_examples": [{"x": 1}]
        }],
        "container": "c",
        "mcp_servers": [],
        "context_management": {},
        "diagnostics": {},
        "inference_geo": "us",
        "user_profile_id": "p",
        "workspace_id": "w",
        "metadata": {"user_id": "u", "extra": 1}
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let paths = loss_paths(&result.losses);
    for path in [
        "/top_k",
        "/tools/0/cache_control",
        "/tools/0/allowed_callers",
        "/tools/0/defer_loading",
        "/tools/0/eager_input_streaming",
        "/tools/0/input_examples",
        "/container",
        "/mcp_servers",
        "/context_management",
        "/diagnostics",
        "/inference_geo",
        "/user_profile_id",
        "/workspace_id",
        "/metadata/extra",
    ] {
        assert!(paths.contains(&path), "missing {path}: {:?}", paths);
    }
}

#[test]
fn image_only_tool_result_stays_valid_for_openai() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "user", "content": "look"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "t1", "name": "view", "input": {}},
                {"type": "tool_use", "id": "t2", "name": "view", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}
                ]},
                {"type": "tool_result", "tool_use_id": "t2", "content": ""}
            ]}
        ]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    let tools = openai["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .collect::<Vec<_>>();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["content"], "");
    assert_eq!(tools[1]["content"], "");
    assert!(loss_paths(&result.losses).contains(&"/messages/2/content/0/content/0"));
}

#[test]
fn missing_response_usage_is_synthesized() {
    let openai = r#"{
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop", "logprobs": null}]
    }"#;
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["usage"]["input_tokens"], 0);
    assert_eq!(anthropic["usage"]["output_tokens"], 0);
    assert!(loss_paths(&result.losses).contains(&"/usage/input_tokens"));
    assert!(loss_paths(&result.losses).contains(&"/usage/output_tokens"));
}

#[test]
fn tool_result_cache_breakpoints_are_preserved() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "t1", "name": "f", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [
                    {"type": "text", "text": "ok", "cache_control": {"type": "ephemeral", "ttl": "5m"}}
                ]}
            ]}
        ]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let openai = body(&result);
    let tool = openai["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert_eq!(tool["content"][0]["text"], "ok");
    assert_eq!(tool["content"][0]["prompt_cache_breakpoint"]["ttl"], "30m");
    assert!(loss_paths(&result.losses).contains(&"/messages/2/content/0/content/0/cache_control"));
}

#[test]
fn reserved_custom_reasoning_field_does_not_corrupt_messages() {
    let anthropic = r#"{
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "thinking", "thinking": "think", "signature": "sig"}, {"type": "text", "text": "answer"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }"#;
    let result = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
        &ConversionOptions {
            thinking: ThinkingField::Custom("content".into()),
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    let openai = body(&result);
    assert_eq!(openai["choices"][0]["message"]["content"], "answer");
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.description.contains("thinking"))
    );
}

#[test]
fn thinking_drop_configuration_applies_to_requests() {
    let openai = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "a", "reasoning_content": "r"}
        ]
    }"#;
    let result = convert_with_options(
        Direction::Input,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
        &ConversionOptions {
            thinking: ThinkingField::Drop,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.path.contains("reasoning_content"))
    );
    let anthropic = body(&result);
    assert_eq!(anthropic["messages"][1]["content"][0]["type"], "text");
}
