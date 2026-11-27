//! OpenAI Chat Completion response → Anthropic Messages response conformance.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn convert(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_output(OPENAI, ANTHROPIC, body);
    validate_anthropic_message(&value);
    (value, losses)
}

use support::openai_completion as completion;

#[test]
fn text_response_maps_to_a_message() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": "answer"}),
        "stop",
        json!({}),
    ));
    assert_eq!(body["type"], "message");
    assert_eq!(body["role"], "assistant");
    assert_eq!(body["id"], "chatcmpl-1");
    assert_eq!(body["model"], "gpt-x");
    assert_eq!(body["content"], json!([{"type": "text", "text": "answer"}]));
    assert_eq!(body["stop_reason"], "end_turn");
    assert_eq!(body["stop_sequence"], Value::Null);
    assert_eq!(
        body["usage"],
        json!({"input_tokens": 10, "output_tokens": 5})
    );
    expect_losses(&losses, &[("/created", LossKind::Dropped)]);
}

#[test]
fn reasoning_content_becomes_a_thinking_block() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": "answer", "reasoning_content": "reason"}),
        "stop",
        json!({}),
    ));
    assert_eq!(
        body["content"][0],
        json!({"type": "thinking", "thinking": "reason", "signature": ""})
    );
    assert_eq!(
        body["content"][1],
        json!({"type": "text", "text": "answer"})
    );
    expect_losses(
        &losses,
        &[(
            "/choices/0/message/reasoning_content",
            LossKind::Synthesized,
        )],
    );
}

#[test]
fn refusal_content_becomes_text() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": null, "refusal": "I can't help"}),
        "content_filter",
        json!({}),
    ));
    assert_eq!(
        body["content"],
        json!([{"type": "text", "text": "I can't help"}])
    );
    assert_eq!(body["stop_reason"], "refusal");
    expect_losses(
        &losses,
        &[("/choices/0/message/refusal", LossKind::Approximated)],
    );
    expect_losses(
        &losses,
        &[("/choices/0/finish_reason", LossKind::Approximated)],
    );
}

#[test]
fn tool_calls_become_tool_use_blocks() {
    let (body, losses) = convert(&completion(
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}},
                {"id": "call_2", "type": "function", "function": {"name": "noop", "arguments": ""}}
            ]
        }),
        "tool_calls",
        json!({}),
    ));
    assert_eq!(body["stop_reason"], "tool_use");
    assert_eq!(
        body["content"],
        json!([
            {"type": "tool_use", "id": "call_1", "name": "get_weather", "input": {"city": "SF"}},
            {"type": "tool_use", "id": "call_2", "name": "noop", "input": {}}
        ])
    );
    expect_losses(
        &losses,
        &[(
            "/choices/0/message/tool_calls/1/function/arguments",
            LossKind::Synthesized,
        )],
    );
}

#[test]
fn truncated_tool_arguments_must_not_vanish() {
    // A response cut off by `max_tokens` can carry partial JSON in
    // `function.arguments`. The tool call itself (id, name, position) is known
    // and must survive so the client can see what was being called; only the
    // arguments are lost.
    let (body, losses) = convert(&completion(
        json!({
            "role": "assistant", "content": "",
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\""}}]
        }),
        "length",
        json!({}),
    ));
    assert_eq!(body["stop_reason"], "max_tokens");
    let tool_use = body["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["type"] == "tool_use")
        .unwrap_or_else(|| panic!("the partial tool call must survive: {body}"));
    assert_eq!(tool_use["id"], "call_1");
    assert_eq!(tool_use["name"], "get_weather");
    assert_eq!(tool_use["input"], json!({}));
    expect_losses(
        &losses,
        &[(
            "/choices/0/message/tool_calls/0/function/arguments",
            LossKind::Invalid,
        )],
    );
}

#[test]
fn legacy_function_call_becomes_tool_use() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": null, "function_call": {"name": "f", "arguments": "{\"a\":1}"}}),
        "function_call",
        json!({}),
    ));
    assert_eq!(body["stop_reason"], "tool_use");
    assert_eq!(body["content"][0]["type"], "tool_use");
    assert_eq!(body["content"][0]["name"], "f");
    assert_eq!(body["content"][0]["input"], json!({"a": 1}));
    expect_loss_kind(&losses, LossKind::Approximated);
}

#[test]
fn finish_reason_matrix() {
    for (finish, stop, lossy) in [
        ("stop", "end_turn", false),
        ("length", "max_tokens", false),
        ("tool_calls", "tool_use", false),
        ("content_filter", "refusal", true),
        ("function_call", "tool_use", true),
    ] {
        let message = if matches!(finish, "tool_calls" | "function_call") {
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
            json!({"role": "assistant", "content": "x"})
        };
        let (body, losses) = convert(&completion(message, finish, json!({})));
        assert_eq!(body["stop_reason"], stop, "finish_reason {finish}");
        assert_eq!(
            losses.iter().any(
                |loss| loss.path == "/finish_reason" || loss.path == "/choices/0/finish_reason"
            ),
            lossy,
            "finish_reason {finish}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn interrupted_generation_is_not_reported_as_a_normal_end() {
    // `insufficient_system_resource` and `aborted` are documented DeepSeek
    // finish reasons; an interrupted generation must not be presented to an
    // Anthropic client as a clean `end_turn`.
    for finish in ["insufficient_system_resource", "aborted"] {
        let (body, _losses) = convert(&completion(
            json!({"role": "assistant", "content": "x"}),
            finish,
            json!({}),
        ));
        assert_ne!(
            body["stop_reason"], "end_turn",
            "finish_reason {finish} describes an interrupted turn"
        );
    }
}

#[test]
fn official_usage_maps_to_anthropic_usage() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": "x"}),
        "stop",
        json!({"usage": {
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "total_tokens": 120,
            "prompt_tokens_details": {"cached_tokens": 30, "cache_write_tokens": 5, "audio_tokens": 2},
            "completion_tokens_details": {"reasoning_tokens": 5, "audio_tokens": 1,
                "accepted_prediction_tokens": 3, "rejected_prediction_tokens": 4}
        }}),
    ));
    assert_eq!(
        body["usage"],
        json!({
            "input_tokens": 65,
            "output_tokens": 20,
            "cache_read_input_tokens": 30,
            "cache_creation_input_tokens": 5,
            "output_tokens_details": {"thinking_tokens": 5}
        })
    );
    expect_losses(
        &losses,
        &[
            (
                "/usage/prompt_tokens_details/audio_tokens",
                LossKind::Dropped,
            ),
            (
                "/usage/completion_tokens_details/audio_tokens",
                LossKind::Dropped,
            ),
            (
                "/usage/completion_tokens_details/accepted_prediction_tokens",
                LossKind::Dropped,
            ),
            (
                "/usage/completion_tokens_details/rejected_prediction_tokens",
                LossKind::Dropped,
            ),
        ],
    );
}

#[test]
fn deepseek_usage_maps_to_anthropic_usage() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": "x", "reasoning_content": "r"}),
        "stop",
        json!({"usage": {
            "prompt_tokens": 589,
            "completion_tokens": 6,
            "total_tokens": 595,
            "prompt_tokens_details": {"cached_tokens": 384},
            "completion_tokens_details": {"reasoning_tokens": 0},
            "prompt_cache_hit_tokens": 384,
            "prompt_cache_miss_tokens": 205
        }}),
    ));
    assert_eq!(body["usage"]["input_tokens"], 205);
    assert_eq!(body["usage"]["cache_read_input_tokens"], 384);
    assert_eq!(body["usage"]["output_tokens"], 6);
    assert_eq!(body["usage"]["output_tokens_details"]["thinking_tokens"], 0);
    expect_losses(&losses, &[("/created", LossKind::Dropped)]);
}

#[test]
fn missing_usage_is_synthesized() {
    let (body, losses) = convert(&json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop", "logprobs": null}]
    }));
    assert_eq!(
        body["usage"],
        json!({"input_tokens": 0, "output_tokens": 0})
    );
    expect_losses(&losses, &[("/usage/input_tokens", LossKind::Synthesized)]);
    expect_losses(&losses, &[("/usage/output_tokens", LossKind::Synthesized)]);
}

#[test]
fn choice_selection_uses_index_zero() {
    let (body, losses) = convert(&json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [
            {"index": 1, "message": {"role": "assistant", "content": "one"}, "finish_reason": "stop", "logprobs": null},
            {"index": 0, "message": {"role": "assistant", "content": "zero"}, "finish_reason": "stop", "logprobs": null}
        ],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    }));
    assert_eq!(body["content"], json!([{"type": "text", "text": "zero"}]));
    expect_losses(&losses, &[("/choices/0", LossKind::Dropped)]);
}

#[test]
fn content_null_without_tool_calls_needs_a_placeholder() {
    let (body, losses) = convert(&completion(
        json!({"role": "assistant", "content": null}),
        "stop",
        json!({}),
    ));
    assert_eq!(body["content"], json!([{"type": "text", "text": ""}]));
    expect_losses(
        &losses,
        &[("/choices/0/message/content", LossKind::Synthesized)],
    );
}

#[test]
fn response_metadata_has_no_anthropic_representation() {
    let (_, losses) = convert(&completion(
        json!({
            "role": "assistant", "content": "x",
            "annotations": [{"type": "url_citation", "url_citation": {"url": "https://e", "title": "t", "start_index": 0, "end_index": 1}}],
            "audio": {"id": "a", "expires_at": 2, "data": "AAAA", "transcript": "tr"}
        }),
        "stop",
        json!({"metadata": {"k": "v"}, "system_fingerprint": "fp_1"}),
    ));
    for path in [
        "/choices/0/message/annotations",
        "/choices/0/message/audio",
        "/metadata",
        "/system_fingerprint",
    ] {
        expect_losses(&losses, &[(path, LossKind::Dropped)]);
    }
}

#[test]
fn service_tier_response_matrix() {
    for (tier, expected) in [
        ("default", "standard"),
        ("priority", "priority"),
        ("auto", "standard"),
        ("flex", "standard"),
        ("scale", "standard"),
        ("fast", "priority"),
    ] {
        let (body, _losses) = convert(&completion(
            json!({"role": "assistant", "content": "x"}),
            "stop",
            json!({"service_tier": tier}),
        ));
        assert_eq!(
            body["usage"]["service_tier"], expected,
            "service_tier {tier}"
        );
    }
}

#[test]
fn missing_finish_reason_is_synthesized() {
    let (body, losses) = convert(&json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": null, "logprobs": null}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    }));
    assert_eq!(body["stop_reason"], "end_turn");
    expect_loss_kind(&losses, LossKind::Synthesized);
}

#[test]
fn deepseek_tool_call_index_extension_is_accepted() {
    let (body, losses) = convert(&completion(
        json!({
            "role": "assistant", "content": null,
            "tool_calls": [{"index": 0, "id": "call_1", "type": "function",
                            "function": {"name": "noop", "arguments": "{}"}}]
        }),
        "tool_calls",
        json!({}),
    ));
    assert_eq!(body["content"][0]["type"], "tool_use");
    expect_no_losses(&losses, &["/choices/0/message/tool_calls/0/index"]);
}

#[test]
fn malformed_response_bodies_are_rejected() {
    for body in [
        json!({"id": "c", "model": "m", "choices": []}),
        json!({"id": "c", "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": 5}, "finish_reason": "stop"}]}),
    ] {
        let error = convert_output_error(OPENAI, ANTHROPIC, &body);
        assert!(
            matches!(error, nazgul::Error::InvalidBody { .. }),
            "{body}: {error}"
        );
    }
}
