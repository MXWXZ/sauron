//! OpenAI Responses request conversion conformance.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn responses_to_anthropic(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_input(RESPONSES, ANTHROPIC, body);
    validate_anthropic_request(&value);
    assert_anthropic_tool_pairing(&value);
    (value, losses)
}

fn responses_to_openai(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_input(RESPONSES, OPENAI, body);
    validate_openai_request(&value);
    assert_openai_tool_pairing(&value);
    (value, losses)
}

fn to_responses(from: nazgul::Format, body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_input(from, RESPONSES, body);
    support::responses::validate_responses_request(&value);
    (value, losses)
}

#[test]
fn responses_request_to_anthropic_preserves_shared_fields() {
    let (body, losses) = responses_to_anthropic(&json!({
        "model": "gpt-5",
        "instructions": "sys",
        "input": [{"role": "user", "content": "hi"}],
        "max_output_tokens": 100,
        "temperature": 0.5,
        "top_p": 0.8,
        "stream": true,
        "reasoning": {"effort": "high"},
        "text": {
            "format": {"type": "json_schema", "name": "out", "schema": {"type": "object"}},
            "verbosity": "low"
        },
        "metadata": {"user_id": "u", "trace": "t"},
        "service_tier": "priority",
        "store": true,
        "tools": [{
            "type": "function",
            "name": "f",
            "description": "d",
            "parameters": {"type": "object", "properties": {"x": {"type": "string"}}},
            "strict": true
        }],
        "tool_choice": {"type": "function", "name": "f"},
        "parallel_tool_calls": false
    }));
    assert_eq!(body["model"], "gpt-5");
    assert_eq!(body["max_tokens"], 100);
    assert_eq!(body["system"], json!([{"type": "text", "text": "sys"}]));
    assert_eq!(body["messages"][0]["content"][0]["text"], "hi");
    assert!(body.get("temperature").is_none());
    assert!(body.get("top_p").is_none());
    assert_eq!(body["stream"], true);
    assert_eq!(body["output_config"]["effort"], "high");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(body["output_config"]["format"]["schema"]["type"], "object");
    assert_eq!(body["metadata"]["user_id"], "u");
    assert_eq!(body["service_tier"], "auto");
    assert_eq!(body["speed"], "fast");
    assert_eq!(body["tools"][0]["name"], "f");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(body["tools"][0]["strict"], true);
    assert_eq!(body["tool_choice"]["type"], "tool");
    assert_eq!(body["tool_choice"]["name"], "f");
    assert_eq!(body["tool_choice"]["disable_parallel_tool_use"], true);
    expect_losses(
        &losses,
        &[
            ("/temperature", LossKind::Dropped),
            ("/top_p", LossKind::Dropped),
            ("/metadata/trace", LossKind::Dropped),
            ("/store", LossKind::Dropped),
            ("/text/verbosity", LossKind::Dropped),
        ],
    );
}

#[test]
fn responses_request_to_openai_preserves_shared_fields() {
    let (body, losses) = responses_to_openai(&json!({
        "model": "gpt-5",
        "instructions": "sys",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "max_output_tokens": 100,
        "temperature": 0.5,
        "top_p": 0.8,
        "stream": true,
        "stream_options": {"include_obfuscation": true},
        "reasoning": {"effort": "high"},
        "text": {
            "format": {"type": "json_schema", "name": "out", "schema": {"type": "object"}},
            "verbosity": "low"
        },
        "metadata": {"user_id": "u", "trace": "t"},
        "safety_identifier": "sid",
        "prompt_cache_key": "pck",
        "store": true,
        "include": ["message.output_text.logprobs"],
        "top_logprobs": 3,
        "tools": [{
            "type": "function",
            "name": "f",
            "description": "d",
            "parameters": {"type": "object"},
            "strict": true
        }],
        "tool_choice": {"type": "function", "name": "f"},
        "parallel_tool_calls": false
    }));
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "sys");
    assert_eq!(body["messages"][1]["content"], "hi");
    assert_eq!(body["max_completion_tokens"], 100);
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["response_format"]["json_schema"]["name"], "out");
    assert_eq!(body["verbosity"], "low");
    assert_eq!(body["user"], "u");
    assert_eq!(body["metadata"], json!({"trace": "t"}));
    assert_eq!(body["safety_identifier"], "sid");
    assert_eq!(body["prompt_cache_key"], "pck");
    assert_eq!(body["store"], true);
    assert_eq!(body["logprobs"], true);
    assert_eq!(body["top_logprobs"], 3);
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert_eq!(body["stream_options"]["include_obfuscation"], true);
    assert_eq!(body["tools"][0]["function"]["name"], "f");
    assert_eq!(body["tool_choice"]["function"]["name"], "f");
    assert_eq!(body["parallel_tool_calls"], false);
    assert!(
        !losses.iter().any(|loss| loss.path == "/metadata/trace"),
        "metadata is representable in Chat Completions: {}",
        describe_losses(&losses)
    );
    expect_losses(&losses, &[]);
}

#[test]
fn chat_request_to_responses_preserves_shared_fields() {
    let (body, losses) = to_responses(
        OPENAI,
        &json!({
            "model": "gpt-5",
            "messages": [
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "hi"}
            ],
            "max_completion_tokens": 100,
            "temperature": 0.5,
            "top_p": 0.8,
            "stream": true,
            "stream_options": {"include_usage": true, "include_obfuscation": true},
            "reasoning_effort": "high",
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "out",
                    "schema": {"type": "object"},
                    "strict": true
                }
            },
            "verbosity": "low",
            "metadata": {"user_id": "u", "trace": "t"},
            "safety_identifier": "sid",
            "prompt_cache_key": "pck",
            "store": true,
            "logprobs": true,
            "top_logprobs": 3,
            "tools": [{
                "type": "function",
                "function": {"name": "f", "description": "d", "parameters": {"type": "object"}, "strict": true}
            }],
            "tool_choice": {"type": "function", "function": {"name": "f"}},
            "parallel_tool_calls": false
        }),
    );
    assert_eq!(body["model"], "gpt-5");
    assert_eq!(body["instructions"], "sys");
    assert_eq!(body["input"], json!([{"role": "user", "content": "hi"}]));
    assert_eq!(body["max_output_tokens"], 100);
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["top_p"], 0.8);
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_obfuscation"], true);
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(body["text"]["format"]["type"], "json_schema");
    assert_eq!(body["text"]["format"]["name"], "out");
    assert_eq!(body["text"]["format"]["strict"], true);
    assert_eq!(body["text"]["verbosity"], "low");
    assert_eq!(body["metadata"], json!({"trace": "t"}));
    assert_eq!(body["user"], "u");
    assert_eq!(body["safety_identifier"], "sid");
    assert_eq!(body["prompt_cache_key"], "pck");
    assert_eq!(body["store"], true);
    assert_eq!(body["top_logprobs"], 3);
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "f");
    assert_eq!(body["tools"][0]["parameters"]["type"], "object");
    assert_eq!(
        body["tool_choice"],
        json!({"type": "function", "name": "f"})
    );
    assert_eq!(body["parallel_tool_calls"], false);
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn anthropic_request_to_responses_preserves_shared_fields() {
    let (body, losses) = to_responses(
        ANTHROPIC,
        &json!({
            "model": "claude",
            "max_tokens": 100,
            "system": [
                {"type": "text", "text": "sys1"},
                {"type": "text", "text": "sys2", "cache_control": {"type": "ephemeral", "ttl": "1h"}}
            ],
            "messages": [
                {"role": "user", "content": [{"type": "text", "text": "hi"}]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "reason", "signature": "sig"},
                    {"type": "text", "text": "answer"},
                    {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"x": 1}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok"}
                ]}
            ],
            "temperature": 0.5,
            "top_p": 0.8,
            "stop_sequences": ["END"],
            "metadata": {"user_id": "u"},
            "service_tier": "standard_only",
            "tools": [{
                "name": "f",
                "description": "d",
                "input_schema": {"type": "object", "properties": {"x": {"type": "number"}}},
                "strict": true
            }],
            "tool_choice": {"type": "tool", "name": "f", "disable_parallel_tool_use": true},
            "output_config": {
                "effort": "high",
                "format": {"type": "json_schema", "schema": {"type": "object"}}
            },
            "thinking": {"type": "adaptive", "display": "summarized"}
        }),
    );
    assert_eq!(body["model"], "claude");
    assert_eq!(body["max_output_tokens"], 100);
    assert_eq!(body["input"][0]["role"], "system");
    assert_eq!(
        body["input"][0]["content"][1]["prompt_cache_breakpoint"]["ttl"],
        "12h"
    );
    assert_eq!(body["input"][1]["content"], "hi");
    assert_eq!(body["input"][2]["type"], "reasoning");
    assert_eq!(body["input"][2]["content"][0]["type"], "reasoning_text");
    assert_eq!(body["input"][2]["content"][0]["text"], "reason");
    assert_eq!(body["input"][2]["encrypted_content"], "sig");
    assert_eq!(
        body["input"][3],
        json!({"role": "assistant", "content": "answer"})
    );
    assert_eq!(body["input"][4]["type"], "function_call");
    assert_eq!(body["input"][4]["call_id"], "toolu_1");
    assert_eq!(body["input"][5]["type"], "function_call_output");
    assert_eq!(body["input"][5]["call_id"], "toolu_1");
    assert_eq!(body["input"][5]["output"], "ok");
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["top_p"], 0.8);
    assert_eq!(body["user"], "u");
    assert_eq!(body["service_tier"], "default");
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "f");
    assert_eq!(
        body["tool_choice"],
        json!({"type": "function", "name": "f"})
    );
    assert_eq!(body["parallel_tool_calls"], false);
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(body["reasoning"]["summary"], "auto");
    assert_eq!(body["text"]["format"]["type"], "json_schema");
    assert_eq!(body["text"]["format"]["name"], "structured_output");
    expect_losses(
        &losses,
        &[("/output_config/format/name", LossKind::Synthesized)],
    );
    expect_losses(
        &losses,
        &[
            ("/stop_sequences", LossKind::Dropped),
            ("/thinking/type", LossKind::Dropped),
            ("/thinking/display", LossKind::Approximated),
        ],
    );
}

#[test]
fn responses_tool_calls_and_outputs_convert_to_anthropic() {
    let (body, _) = responses_to_anthropic(&json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{\"x\":1}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
            {"type": "custom_tool_call", "call_id": "call_2", "name": "code", "input": "print(1)"},
            {"type": "custom_tool_call_output", "call_id": "call_2", "output": [{"type": "input_text", "text": "done"}]}
        ]
    }));
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
    assert_eq!(body["messages"][1]["content"][0]["input"], json!({"x": 1}));
    assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call_1");
    assert_eq!(
        body["messages"][3]["content"][0]["input"],
        json!({"input": "print(1)"})
    );
    assert_eq!(body["messages"][4]["content"][0]["content"], "done");
}

#[test]
fn responses_tool_calls_and_outputs_convert_to_openai() {
    let (body, _) = responses_to_openai(&json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{\"x\":1}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
            {"type": "custom_tool_call", "call_id": "call_2", "name": "code", "input": "print(1)"},
            {"type": "custom_tool_call_output", "call_id": "call_2", "output": "done"}
        ]
    }));
    let assistant = &body["messages"][1];
    assert_eq!(assistant["tool_calls"][0]["type"], "function");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "f");
    let custom = &body["messages"][3]["tool_calls"][0];
    assert_eq!(custom["type"], "custom");
    assert_eq!(custom["custom"]["name"], "code");
    assert_eq!(custom["custom"]["input"], "print(1)");
    assert_eq!(body["messages"][4]["role"], "tool");
    assert_eq!(body["messages"][4]["tool_call_id"], "call_2");
}

#[test]
fn responses_reasoning_items_become_thinking_blocks() {
    let (body, _) = responses_to_anthropic(&json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "q"},
            {"type": "reasoning", "id": "rs_1", "summary": [], "content": [{"type": "reasoning_text", "text": "reason"}], "encrypted_content": "enc"},
            {"role": "assistant", "content": "answer"}
        ]
    }));
    assert_eq!(body["messages"][1]["content"][0]["type"], "thinking");
    assert_eq!(body["messages"][1]["content"][0]["thinking"], "reason");
    assert_eq!(body["messages"][1]["content"][0]["signature"], "enc");
}

#[test]
fn responses_builtin_items_and_state_fields_are_reported() {
    let (_, losses) = responses_to_openai(&json!({
        "model": "m",
        "previous_response_id": "resp_1",
        "conversation": "conv_1",
        "background": true,
        "include": ["reasoning.encrypted_content"],
        "max_tool_calls": 3,
        "truncation": "auto",
        "context_management": [{"type": "compaction"}],
        "prompt": {"id": "pmpt_1"},
        "input": [
            {"role": "user", "content": "q"},
            {"type": "item_reference", "id": "msg_1"},
            {"type": "web_search_call", "id": "ws_1", "status": "completed"}
        ],
        "tools": [{"type": "web_search"}]
    }));
    for path in [
        "/previous_response_id",
        "/conversation",
        "/background",
        "/include/0",
        "/max_tool_calls",
        "/truncation",
        "/context_management",
        "/prompt",
        "/input/1",
        "/input/2",
    ] {
        assert!(
            loss_paths(&losses).contains(&path),
            "missing loss at {path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_strict_mode() {
    let clean = json!({
        "model": "m",
        "input": "hi",
        "max_output_tokens": 16
    });
    convert_input_with(
        RESPONSES,
        OPENAI,
        &clean,
        &nazgul::ConversionOptions {
            strict: true,
            ..options()
        },
    );

    let lossy = json!({
        "model": "m",
        "previous_response_id": "resp_1",
        "input": "hi"
    });
    let error = nazgul::convert_with_options(
        nazgul::Direction::Input,
        RESPONSES,
        OPENAI,
        &lossy.to_string(),
        &nazgul::ConversionOptions {
            strict: true,
            ..options()
        },
    )
    .unwrap_err();
    assert!(matches!(error, nazgul::Error::Lossy { .. }));
}

#[test]
fn chat_custom_tool_calls_and_definitions_to_responses() {
    let (body, losses) = to_responses(
        OPENAI,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "go"},
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "custom",
                        "custom": {"name": "code", "input": "print(1)"}
                    }]
                },
                {"role": "tool", "tool_call_id": "call_1", "content": "done"}
            ],
            "tools": [{
                "type": "custom",
                "custom": {
                    "name": "code",
                    "description": "run",
                    "format": {"type": "grammar", "syntax": "lark", "definition": "x"}
                }
            }],
            "tool_choice": {"type": "custom", "custom": {"name": "code"}}
        }),
    );
    assert_eq!(body["tools"][0]["type"], "custom");
    assert_eq!(body["tools"][0]["name"], "code");
    assert_eq!(body["tools"][0]["format"]["type"], "grammar");
    assert_eq!(
        body["tool_choice"],
        json!({"type": "custom", "name": "code"})
    );
    assert_eq!(body["input"][1]["type"], "custom_tool_call");
    assert_eq!(body["input"][1]["call_id"], "call_1");
    assert_eq!(body["input"][1]["input"], "print(1)");
    assert_eq!(body["input"][2]["type"], "custom_tool_call_output");
    assert_eq!(body["input"][2]["output"], "done");
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn responses_multimedia_input_converts() {
    let request = json!({
        "model": "m",
        "input": [{
            "role": "user",
            "content": [
                {"type": "input_text", "text": "look"},
                {
                    "type": "input_image",
                    "image_url": "data:image/png;base64,AAAA",
                    "detail": "high",
                    "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "12h"}
                },
                {
                    "type": "input_file",
                    "filename": "doc.pdf",
                    "file_data": "JVBERi0="
                },
                {
                    "type": "input_audio",
                    "input_audio": {"data": "AAAA", "format": "wav"}
                }
            ]
        }]
    });
    let (anthropic, losses) = responses_to_anthropic(&request);
    let content = &anthropic["messages"][0]["content"];
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert_eq!(content[1]["cache_control"]["ttl"], "1h");
    assert_eq!(content[2]["type"], "document");
    assert_eq!(content[2]["source"]["media_type"], "application/pdf");
    assert!(
        losses.iter().any(|loss| loss.description.contains("audio")),
        "{}",
        describe_losses(&losses)
    );

    let (openai, _) = responses_to_openai(&request);
    let content = &openai["messages"][0]["content"];
    assert_eq!(content[1]["type"], "image_url");
    assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AAAA");
    assert_eq!(content[2]["type"], "file");
    assert_eq!(content[2]["file"]["filename"], "doc.pdf");
    assert_eq!(content[3]["type"], "input_audio");
    assert_eq!(content[3]["input_audio"]["format"], "wav");
}
