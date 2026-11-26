mod support;

use nazgul::{
    ConversionOptions, Direction, Format, LossKind, ThinkingField, TimestampPolicy, convert,
    convert_with_options,
};
use serde_json::{Value, json};
use support::{
    convert_input_output as input, convert_output_output as output, json_body, loss_paths,
};

#[test]
fn openai_request_to_anthropic_basic() {
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        r#"{
            "model": "m",
            "messages": [
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "hi"}
            ],
            "max_tokens": 100,
            "temperature": 0.5,
            "stop": "END",
            "stream": true
        }"#,
    );
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.path == "/temperature" && loss.kind == LossKind::Dropped),
        "losses: {:?}",
        result.losses
    );
    let body = json_body(&result);
    assert_eq!(body["model"], "m");
    assert_eq!(body["max_tokens"], 100);
    assert_eq!(body["system"][0]["text"], "sys");
    assert_eq!(body["messages"][0]["content"][0]["text"], "hi");
    assert!(body.get("temperature").is_none());
    assert_eq!(body["stop_sequences"], json!(["END"]));
    assert_eq!(body["stream"], true);
}

#[test]
fn anthropic_request_to_openai_basic() {
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        r#"{
            "model": "m",
            "max_tokens": 100,
            "system": "sys",
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.5,
            "stop_sequences": ["END"],
            "metadata": {"user_id": "u"},
            "stream": true
        }"#,
    );
    assert!(result.losses.is_empty(), "losses: {:?}", result.losses);
    let body = json_body(&result);
    assert_eq!(body["model"], "m");
    assert_eq!(body["max_completion_tokens"], 100);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "sys");
    assert_eq!(body["messages"][1]["content"], "hi");
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["stop"], json!(["END"]));
    assert_eq!(body["user"], "u");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
}

#[test]
fn openai_request_without_max_tokens_synthesizes_anthropic_limit() {
    let options = ConversionOptions {
        default_max_tokens: 4096,
        ..ConversionOptions::default()
    };
    let result = convert_with_options(
        Direction::Input,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#,
        &options,
    )
    .unwrap();
    assert_eq!(json_body(&result)["max_tokens"], 4096);
    assert!(
        result
            .losses
            .iter()
            .any(|loss| { loss.path == "/max_tokens" && loss.kind == LossKind::Synthesized })
    );
}

#[test]
fn tools_and_tool_calls_round_trip() {
    let openai = r#"{
        "model": "m",
        "messages": [
            {"role": "user", "content": "weather?"},
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [
                    {
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "weather", "arguments": "{\"city\":\"SF\"}"}
                    }
                ]
            },
            {"role": "tool", "tool_call_id": "call_1", "content": "sunny"}
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "weather",
                "description": "Get weather",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
                "strict": true
            }
        }],
        "tool_choice": {"type": "function", "function": {"name": "weather"}},
        "parallel_tool_calls": false,
        "max_tokens": 100
    }"#;
    let anthropic = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let body = json_body(&anthropic);
    assert_eq!(body["tools"][0]["name"], "weather");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(body["tools"][0]["strict"], true);
    assert_eq!(body["tool_choice"]["type"], "tool");
    assert_eq!(body["tool_choice"]["name"], "weather");
    assert_eq!(body["tool_choice"]["disable_parallel_tool_use"], true);
    assert_eq!(body["messages"][2]["role"], "user");
    assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call_1");

    let back = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &anthropic.body,
    );
    let back = json_body(&back);
    assert_eq!(back["tools"][0]["function"]["name"], "weather");
    assert_eq!(back["tool_choice"]["function"]["name"], "weather");
    assert_eq!(back["parallel_tool_calls"], false);
    assert_eq!(back["messages"][2]["role"], "tool");
    assert_eq!(back["messages"][2]["tool_call_id"], "call_1");
    let arguments = back["messages"][1]["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(arguments).unwrap(),
        json!({"city":"SF"})
    );
}

#[test]
fn image_and_document_mapping() {
    let openai = r#"{
        "model": "m",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA", "detail": "high"}},
                {"type": "file", "file": {"filename": "doc.pdf", "file_data": "JVBERi0="}}
            ]
        }],
        "max_tokens": 10
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let body = json_body(&result);
    let content = &body["messages"][0]["content"];
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert_eq!(content[1]["source"]["data"], "AAAA");
    assert_eq!(content[2]["type"], "document");
    assert_eq!(content[2]["source"]["type"], "base64");
    assert_eq!(content[2]["source"]["media_type"], "application/pdf");
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.path.contains("detail"))
    );

    let back = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        &result.body,
    );
    let back = json_body(&back);
    assert_eq!(
        back["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(
        back["messages"][0]["content"][2]["file"]["file_data"],
        "data:application/pdf;base64,JVBERi0="
    );
}

#[test]
fn plain_text_document_maps_to_openai_text_part() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{
            "role": "user",
            "content": [{
                "type": "document",
                "title": "notes.txt",
                "source": {"type": "text", "media_type": "text/plain", "data": "hello"}
            }]
        }]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let body = json_body(&result);
    // Chat Completions accepts only PDF file parts; text documents become
    // ordinary text content parts.
    assert_eq!(body["messages"][0]["content"], "hello");
}

#[test]
fn thinking_mapping_is_configurable() {
    let response = r#"{
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "thinking", "thinking": "reason", "signature": "sig"}, {"type": "text", "text": "answer"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 2}
    }"#;

    let default = output(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
    );
    let body = json_body(&default);
    assert_eq!(body["choices"][0]["message"]["reasoning_content"], "reason");
    assert!(
        default
            .losses
            .iter()
            .any(|loss| loss.path.contains("signature"))
    );

    let reasoning = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
        &ConversionOptions {
            thinking: ThinkingField::Reasoning,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        json_body(&reasoning)["choices"][0]["message"]["reasoning"],
        "reason"
    );

    let custom = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
        &ConversionOptions {
            thinking: ThinkingField::Custom("reasoning_details".into()),
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        json_body(&custom)["choices"][0]["message"]["reasoning_details"],
        "reason"
    );

    let dropped = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
        &ConversionOptions {
            thinking: ThinkingField::Drop,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    let body = json_body(&dropped);
    assert!(
        body["choices"][0]["message"]
            .get("reasoning_content")
            .is_none()
    );
    assert!(body["choices"][0]["message"].get("reasoning").is_none());
    assert!(
        dropped
            .losses
            .iter()
            .any(|loss| loss.description.contains("thinking"))
    );
}

#[test]
fn openai_reasoning_response_gets_unsigned_thinking_block() {
    let response = r#"{
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "answer", "reasoning_content": "reason"},
            "finish_reason": "stop",
            "logprobs": null
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}
    }"#;
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        response,
    );
    let body = json_body(&result);
    assert_eq!(body["content"][0]["type"], "thinking");
    assert_eq!(body["content"][0]["thinking"], "reason");
    assert_eq!(body["content"][0]["signature"], "");
    assert_eq!(body["content"][1]["text"], "answer");
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.path == "/choices/0/message/reasoning_content"
                && loss.kind == LossKind::Synthesized)
    );
    assert!(loss_paths(&result.losses).contains(&"/created"));
}

#[test]
fn structured_output_mapping() {
    let openai = r#"{
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "max_tokens": 10,
        "response_format": {
            "type": "json_schema",
            "json_schema": {
                "name": "out",
                "description": "d",
                "strict": true,
                "schema": {"type": "object", "properties": {"x": {"type": "string"}}}
            }
        }
    }"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let body = json_body(&result);
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(
        body["output_config"]["format"]["schema"]["properties"]["x"]["type"],
        "string"
    );
    assert!(loss_paths(&result.losses).contains(&"/response_format/json_schema/name"));
    assert!(loss_paths(&result.losses).contains(&"/response_format/json_schema/description"));

    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{"role": "user", "content": "hi"}],
        "output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}}
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let body = json_body(&result);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["name"],
        "structured_output"
    );
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized)
    );
}

#[test]
fn cache_ttl_mapping_reports_approximation() {
    let anthropic = r#"{
        "model": "m",
        "max_tokens": 10,
        "messages": [{
            "role": "user",
            "content": [{
                "type": "text",
                "text": "hi",
                "cache_control": {"type": "ephemeral", "ttl": "1h"}
            }]
        }]
    }"#;
    let result = input(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let body = json_body(&result);
    assert_eq!(
        body["messages"][0]["content"][0]["prompt_cache_breakpoint"]["ttl"],
        "12h"
    );
    assert!(
        result
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated)
    );
}

#[test]
fn error_body_mapping() {
    let openai =
        r#"{"error":{"message":"bad","type":"invalid_request_error","param":"model","code":"x"}}"#;
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai,
    );
    let body = json_body(&result);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["message"], "bad");
    assert!(loss_paths(&result.losses).contains(&"/error/param"));
    assert!(loss_paths(&result.losses).contains(&"/error/code"));

    let anthropic =
        r#"{"type":"error","error":{"type":"billing_error","message":"pay"},"request_id":"req_1"}"#;
    let result = output(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    );
    let body = json_body(&result);
    assert_eq!(body["error"]["type"], "insufficient_quota");
    assert_eq!(body["error"]["message"], "pay");
    assert!(loss_paths(&result.losses).contains(&"/request_id"));
}

#[test]
fn multiple_choices_take_first_and_report_losses() {
    let response = r#"{
        "id": "x",
        "object": "chat.completion",
        "created": 0,
        "model": "m",
        "choices": [
            {"index": 0, "message": {"role": "assistant", "content": "a"}, "finish_reason": "stop", "logprobs": null},
            {"index": 1, "message": {"role": "assistant", "content": "b"}, "finish_reason": "stop", "logprobs": null}
        ],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    }"#;
    let result = output(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        response,
    );
    let body = json_body(&result);
    assert_eq!(body["content"][0]["text"], "a");
    assert!(loss_paths(&result.losses).contains(&"/choices/1"));
}

#[test]
fn strict_mode_rejects_lossy_conversion() {
    let body = r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#;
    let error = convert_with_options(
        Direction::Input,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        body,
        &ConversionOptions {
            strict: true,
            ..ConversionOptions::default()
        },
    )
    .unwrap_err();
    assert!(matches!(error, nazgul::Error::Lossy { .. }));

    let clean = r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"max_tokens":10}"#;
    convert_with_options(
        Direction::Input,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        clean,
        &ConversionOptions {
            strict: true,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
}

#[test]
fn identity_and_invalid_input() {
    let body = r#"{"model":"m","messages":[]}"#;
    let result = input(
        Format::OpenAiChatCompletions,
        Format::OpenAiChatCompletions,
        body,
    );
    assert_eq!(result.body, body);
    assert!(result.losses.is_empty());

    assert!(
        convert(
            Direction::Input,
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            ""
        )
        .is_err()
    );
    assert!(
        convert(
            Direction::Input,
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            "{not json"
        )
        .is_err()
    );
}

#[test]
fn timestamp_policy_is_configurable() {
    let response = r#"{
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "text", "text": "hi"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }"#;
    let result = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
        &ConversionOptions {
            timestamp: TimestampPolicy::Fixed(123),
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    assert_eq!(json_body(&result)["created"], 123);

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let result = convert_with_options(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        response,
        &ConversionOptions {
            timestamp: TimestampPolicy::Now,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    let created = json_body(&result)["created"].as_i64().unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(created >= before && created <= after);
}
