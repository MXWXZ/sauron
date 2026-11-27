//! OpenAI Responses response-body conversion conformance.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn responses_to_chat(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_output(RESPONSES, OPENAI, body);
    validate_openai_completion(&value);
    (value, losses)
}

fn responses_to_anthropic(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_output(RESPONSES, ANTHROPIC, body);
    validate_anthropic_message(&value);
    (value, losses)
}

fn to_responses(from: nazgul::Format, body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_output(from, RESPONSES, body);
    support::responses::validate_responses_response(&value);
    (value, losses)
}

fn rich_response() -> Value {
    json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 123,
        "status": "completed",
        "model": "gpt-5",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_1",
                "summary": [{"type": "summary_text", "text": "reason"}],
                "encrypted_content": "enc",
                "status": "completed"
            },
            {
                "type": "message",
                "id": "msg_1",
                "status": "completed",
                "role": "assistant",
                "content": [
                    {"type": "output_text", "text": "answer", "annotations": [], "logprobs": []}
                ]
            },
            {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_1",
                "name": "f",
                "arguments": "{\"x\":1}",
                "status": "completed"
            }
        ],
        "usage": {
            "input_tokens": 10,
            "input_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 1},
            "output_tokens": 5,
            "output_tokens_details": {"reasoning_tokens": 1},
            "total_tokens": 15
        },
        "service_tier": "priority",
        "metadata": {}
    })
}

#[test]
fn responses_response_to_chat() {
    let (body, losses) = responses_to_chat(&rich_response());
    assert_eq!(body["id"], "resp_1");
    assert_eq!(body["created"], 123);
    assert_eq!(body["model"], "gpt-5");
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    let message = &body["choices"][0]["message"];
    assert_eq!(message["content"], "answer");
    assert_eq!(message["reasoning_content"], "reason");
    assert_eq!(message["tool_calls"][0]["type"], "function");
    assert_eq!(message["tool_calls"][0]["function"]["name"], "f");
    assert_eq!(
        serde_json::from_str::<Value>(
            message["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        json!({"x": 1})
    );
    assert_eq!(body["usage"]["prompt_tokens"], 10);
    assert_eq!(body["usage"]["completion_tokens"], 5);
    assert_eq!(body["usage"]["prompt_tokens_details"]["cached_tokens"], 2);
    assert_eq!(
        body["usage"]["prompt_tokens_details"]["cache_write_tokens"],
        1
    );
    assert_eq!(
        body["usage"]["completion_tokens_details"]["reasoning_tokens"],
        1
    );
    assert_eq!(body["service_tier"], "priority");
    expect_losses(
        &losses,
        &[("/output/0/encrypted_content", LossKind::Dropped)],
    );
}

#[test]
fn responses_response_to_anthropic() {
    let (body, losses) = responses_to_anthropic(&rich_response());
    assert_eq!(body["id"], "resp_1");
    assert_eq!(body["model"], "gpt-5");
    assert_eq!(body["stop_reason"], "tool_use");
    assert_eq!(body["content"][0]["type"], "thinking");
    assert_eq!(body["content"][0]["thinking"], "reason");
    assert_eq!(body["content"][0]["signature"], "enc");
    assert_eq!(body["content"][1]["type"], "text");
    assert_eq!(body["content"][1]["text"], "answer");
    assert_eq!(body["content"][2]["type"], "tool_use");
    assert_eq!(body["content"][2]["id"], "call_1");
    assert_eq!(body["usage"]["input_tokens"], 7);
    assert_eq!(body["usage"]["cache_read_input_tokens"], 2);
    assert_eq!(body["usage"]["cache_creation_input_tokens"], 1);
    assert_eq!(body["usage"]["output_tokens"], 5);
    assert_eq!(body["usage"]["output_tokens_details"]["thinking_tokens"], 1);
    assert_eq!(body["usage"]["service_tier"], "priority");
    expect_losses(&losses, &[("/created_at", LossKind::Dropped)]);
}

#[test]
fn responses_incomplete_maps_to_length() {
    let mut response = rich_response();
    response["status"] = json!("incomplete");
    response["incomplete_details"] = json!({"reason": "max_output_tokens"});
    let (chat, _) = responses_to_chat(&response);
    assert_eq!(chat["choices"][0]["finish_reason"], "length");
    let (anthropic, _) = responses_to_anthropic(&response);
    assert_eq!(anthropic["stop_reason"], "max_tokens");

    response["incomplete_details"] = json!({"reason": "content_filter"});
    let (chat, _) = responses_to_chat(&response);
    assert_eq!(chat["choices"][0]["finish_reason"], "content_filter");
    let (anthropic, _) = responses_to_anthropic(&response);
    assert_eq!(anthropic["stop_reason"], "refusal");
}

#[test]
fn chat_completion_to_responses() {
    let (body, losses) = to_responses(
        OPENAI,
        &json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 456,
            "model": "gpt-5",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "answer",
                    "reasoning_content": "reason",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "f", "arguments": "{\"x\":1}"}
                    }]
                },
                "finish_reason": "tool_calls",
                "logprobs": null
            }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15,
                "prompt_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 1},
                "completion_tokens_details": {"reasoning_tokens": 1}
            },
            "service_tier": "priority"
        }),
    );
    assert_eq!(body["id"], "chatcmpl-1");
    assert_eq!(body["created_at"], 456);
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["type"], "reasoning");
    assert_eq!(body["output"][0]["content"][0]["text"], "reason");
    assert_eq!(body["output"][1]["type"], "message");
    assert_eq!(body["output"][1]["content"][0]["text"], "answer");
    assert_eq!(body["output"][2]["type"], "function_call");
    assert_eq!(body["output"][2]["call_id"], "call_1");
    assert_eq!(body["usage"]["input_tokens"], 10);
    assert_eq!(body["usage"]["input_tokens_details"]["cached_tokens"], 2);
    assert_eq!(
        body["usage"]["input_tokens_details"]["cache_write_tokens"],
        1
    );
    assert_eq!(body["usage"]["output_tokens"], 5);
    assert_eq!(
        body["usage"]["output_tokens_details"]["reasoning_tokens"],
        1
    );
    assert_eq!(body["service_tier"], "priority");
    for path in [
        "/output/0/id",
        "/output/1/id",
        "/parallel_tool_calls",
        "/tool_choice",
        "/tools",
    ] {
        assert!(
            has_loss(&losses, path, LossKind::Synthesized),
            "missing synthesized loss at {path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn anthropic_message_to_responses() {
    let (body, losses) = to_responses(
        ANTHROPIC,
        &json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "claude",
            "content": [
                {"type": "thinking", "thinking": "reason", "signature": "enc"},
                {"type": "text", "text": "answer"},
                {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"x": 1}}
            ],
            "stop_reason": "tool_use",
            "stop_sequence": null,
            "usage": {
                "input_tokens": 7,
                "cache_read_input_tokens": 2,
                "cache_creation_input_tokens": 1,
                "output_tokens": 5,
                "output_tokens_details": {"thinking_tokens": 1},
                "service_tier": "priority"
            }
        }),
    );
    assert_eq!(body["id"], "msg_1");
    assert_eq!(body["model"], "claude");
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["type"], "reasoning");
    assert_eq!(body["output"][0]["content"][0]["text"], "reason");
    assert_eq!(body["output"][0]["encrypted_content"], "enc");
    assert_eq!(body["output"][1]["type"], "message");
    assert_eq!(body["output"][1]["content"][0]["text"], "answer");
    assert_eq!(body["output"][2]["type"], "function_call");
    assert_eq!(body["output"][2]["call_id"], "toolu_1");
    assert_eq!(body["usage"]["input_tokens"], 10);
    assert_eq!(body["usage"]["input_tokens_details"]["cached_tokens"], 2);
    assert_eq!(
        body["usage"]["input_tokens_details"]["cache_write_tokens"],
        1
    );
    assert_eq!(body["service_tier"], "priority");
    expect_losses(&losses, &[("/created_at", LossKind::Synthesized)]);
}

#[test]
fn failed_response_becomes_error_body() {
    let failed = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1,
        "status": "failed",
        "model": "gpt-5",
        "output": [],
        "error": {"code": "server_error", "message": "boom", "param": null, "type": "server_error"}
    });
    let (body, losses) = convert_output(RESPONSES, OPENAI, &failed);
    validate_openai_error(&body);
    assert_eq!(body["error"]["message"], "boom");
    assert_eq!(body["error"]["type"], "server_error");
    assert_eq!(body["error"]["code"], "server_error");
    for path in ["/id", "/status"] {
        assert!(
            loss_paths(&losses).contains(&path),
            "missing loss at {path}: {}",
            describe_losses(&losses)
        );
    }

    let (body, _) = convert_output(RESPONSES, ANTHROPIC, &failed);
    validate_anthropic_error(&body);
    assert_eq!(body["error"]["message"], "boom");
    assert_eq!(body["error"]["type"], "api_error");

    let chat_error = json!({"error": {"message": "bad", "type": "invalid_request_error", "param": "model", "code": "x"}});
    let (body, _) = convert_output(OPENAI, RESPONSES, &chat_error);
    assert_eq!(body["error"]["message"], "bad");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["param"], "model");
    assert_eq!(body["error"]["code"], "x");
}

#[test]
fn responses_output_losses_are_reported() {
    let response = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1,
        "status": "completed",
        "model": "m",
        "output": [
            {
                "type": "message",
                "id": "msg_1",
                "status": "completed",
                "role": "assistant",
                "phase": "final_answer",
                "content": [{
                    "type": "output_text",
                    "text": "answer",
                    "annotations": [{"type": "url_citation", "url": "https://example.com"}],
                    "logprobs": [{"token": "a", "logprob": -0.1}]
                }]
            },
            {"type": "web_search_call", "id": "ws_1", "status": "completed"}
        ],
        "usage": {
            "input_tokens": 1,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
            "output_tokens": 1,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 2
        }
    });
    let (chat, losses) = responses_to_chat(&response);
    assert_eq!(
        chat["choices"][0]["logprobs"]["content"],
        json!([{
            "token": "a",
            "logprob": -0.1,
            "bytes": Value::Null,
            "top_logprobs": []
        }])
    );
    assert_eq!(
        chat["choices"][0]["message"]["annotations"],
        json!([{"type": "url_citation", "url_citation": {
            "url": "https://example.com",
            "title": "",
            "start_index": 0,
            "end_index": 0
        }}])
    );
    for path in ["/output/0/phase", "/output/1"] {
        assert!(
            loss_paths(&losses).contains(&path),
            "missing loss at {path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_usage_breakdown_maps_between_openai_protocols() {
    let mut response = rich_response();
    response["usage"]["input_tokens_details"]["cache_write_tokens_details"] =
        json!({"ttl_30m_tokens": 1, "ttl_12h_tokens": 0});
    let (chat, _) = responses_to_chat(&response);
    assert_eq!(
        chat["usage"]["prompt_tokens_details"]["cache_write_tokens"],
        1
    );
    let (back, losses) = to_responses(OPENAI, &chat);
    assert_eq!(
        back["usage"]["input_tokens_details"]["cache_write_tokens"],
        1
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.contains("cache_write_tokens_details")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn null_error_is_not_mistaken_for_an_error_body() {
    let mut response = rich_response();
    response["error"] = Value::Null;
    let (body, _) = responses_to_chat(&response);
    assert_eq!(body["choices"][0]["message"]["content"], "answer");
}

#[test]
fn responses_identity_is_verbatim() {
    let body = rich_response();
    let output = convert_output_output(RESPONSES, RESPONSES, &body.to_string());
    assert_eq!(output.body, body.to_string());
    assert!(output.losses.is_empty());
}

#[test]
fn responses_error_target_is_a_standard_envelope() {
    let chat_error = json!({
        "error": {
            "message": "bad",
            "type": "invalid_request_error",
            "param": "model",
            "code": "x"
        }
    });
    let (body, _) = convert_output(OPENAI, RESPONSES, &chat_error);
    support::responses::validate_responses_error(&body);
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["message"], "bad");
}

#[test]
fn anthropic_refusal_becomes_a_responses_refusal_part() {
    let (body, losses) = to_responses(
        ANTHROPIC,
        &json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "claude",
            "content": [{"type": "text", "text": "no"}],
            "stop_reason": "refusal",
            "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }),
    );
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["content"][0]["type"], "output_text");
    assert_eq!(body["output"][0]["content"][0]["text"], "no");
    // Refusal content blocks are text in Anthropic; the stop reason becomes a
    // completed Responses status.
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/created_at" && loss.kind == LossKind::Synthesized),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_multiple_text_parts_concatenate_for_chat() {
    let (body, losses) = responses_to_chat(&json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1,
        "status": "completed",
        "model": "m",
        "output": [{
            "type": "message",
            "id": "msg_1",
            "status": "completed",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "a", "annotations": [], "logprobs": []},
                {"type": "output_text", "text": "b", "annotations": [], "logprobs": []}
            ]
        }],
        "usage": {
            "input_tokens": 1,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
            "output_tokens": 1,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 2
        }
    }));
    assert_eq!(body["choices"][0]["message"]["content"], "ab");
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("concatenated")),
        "{}",
        describe_losses(&losses)
    );
}
