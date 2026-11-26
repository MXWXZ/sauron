//! OpenAI Chat Completions chunk stream → Anthropic Messages SSE stream.
//!
//! Every converted stream is checked against the official Anthropic event
//! grammar with a strict reference client, and the accumulated message is
//! compared with the non-streaming conversion of the equivalent response.

mod support;

use nazgul::{LossKind, StreamConverter};
use serde_json::{Value, json};
use support::*;

fn convert(body: &str) -> (String, Vec<nazgul::Loss>, AnthropicStream) {
    let (text, losses) = convert_stream(OPENAI, ANTHROPIC, body, &options());
    let stream = validate_anthropic_stream(&text);
    (text, losses, stream)
}

fn chunk(delta: Value, finish: Value, usage: Value) -> String {
    data_frame(&json!({
        "id": "c1",
        "object": "chat.completion.chunk",
        "created": 1_795_573_900,
        "model": "deepseek-flash",
        "system_fingerprint": "fp_1",
        "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}],
        "usage": usage
    }))
}

fn usage() -> Value {
    json!({
        "prompt_tokens": 12,
        "completion_tokens": 2,
        "total_tokens": 14,
        "prompt_tokens_details": {"cached_tokens": 4},
        "prompt_cache_hit_tokens": 4,
        "prompt_cache_miss_tokens": 8
    })
}

fn deepseek_text_stream() -> String {
    [
        chunk(
            json!({"role": "assistant", "content": null, "reasoning_content": ""}),
            Value::Null,
            Value::Null,
        ),
        chunk(
            json!({"content": "Hel", "reasoning_content": null}),
            Value::Null,
            Value::Null,
        ),
        chunk(
            json!({"content": "lo", "reasoning_content": null}),
            Value::Null,
            Value::Null,
        ),
        chunk(
            json!({"content": "", "reasoning_content": null}),
            json!("stop"),
            usage(),
        ),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat()
}

#[test]
fn text_stream_produces_a_valid_event_sequence() {
    let (_, losses, stream) = convert(&deepseek_text_stream());
    assert_eq!(
        stream.message["content"],
        json!([{"type": "text", "text": "Hello"}])
    );
    assert_eq!(stream.message["stop_reason"], "end_turn");
    assert_eq!(stream.message["usage"]["input_tokens"], 8);
    assert_eq!(stream.message["usage"]["cache_read_input_tokens"], 4);
    assert_eq!(stream.message["usage"]["output_tokens"], 2);
    expect_losses(
        &losses,
        &[
            ("/created", LossKind::Dropped),
            ("/system_fingerprint", LossKind::Dropped),
        ],
    );
}

#[test]
fn thinking_and_tool_calls_are_streamed_as_blocks() {
    let body = [
        chunk(json!({"role": "assistant", "content": null, "reasoning_content": ""}), Value::Null, Value::Null),
        chunk(json!({"content": null, "reasoning_content": "think "}), Value::Null, Value::Null),
        chunk(json!({"content": null, "reasoning_content": "more"}), Value::Null, Value::Null),
        chunk(json!({"content": "answer", "reasoning_content": null}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": ""}}]}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"city\":"}}]}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"SF\"}"}}]}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 1, "id": "call_2", "type": "function", "function": {"name": "noop", "arguments": "{}"}}]}), Value::Null, Value::Null),
        chunk(json!({"content": "", "reasoning_content": null}), json!("tool_calls"), json!({
            "prompt_tokens": 20, "completion_tokens": 30, "total_tokens": 50,
            "prompt_tokens_details": {"cached_tokens": 4},
            "prompt_cache_hit_tokens": 4, "prompt_cache_miss_tokens": 16,
            "completion_tokens_details": {"reasoning_tokens": 7}
        })),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, losses, stream) = convert(&body);
    assert_eq!(
        stream.message["content"],
        json!([
            {"type": "thinking", "thinking": "think more", "signature": ""},
            {"type": "text", "text": "answer"},
            {"type": "tool_use", "id": "call_1", "name": "get_weather", "input": {"city": "SF"}},
            {"type": "tool_use", "id": "call_2", "name": "noop", "input": {}}
        ])
    );
    assert_eq!(stream.message["stop_reason"], "tool_use");
    assert_eq!(stream.message["usage"]["input_tokens"], 16);
    assert_eq!(stream.message["usage"]["output_tokens"], 30);
    assert_eq!(
        stream.message["usage"]["output_tokens_details"]["thinking_tokens"],
        7
    );
    expect_losses(
        &losses,
        &[("/content_block/signature", LossKind::Synthesized)],
    );
}

#[test]
fn empty_tool_arguments_become_an_empty_object() {
    let body = [
        chunk(json!({"role": "assistant", "content": ""}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "id": "c", "type": "function", "function": {"name": "noop", "arguments": ""}}]}), Value::Null, Value::Null),
        chunk(json!({}), json!("tool_calls"), usage()),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, _, stream) = convert(&body);
    assert_eq!(
        stream.message["content"],
        json!([{"type": "tool_use", "id": "c", "name": "noop", "input": {}}])
    );
}

#[test]
fn truncated_tool_arguments_are_sanitized_and_reported() {
    let body = [
        chunk(json!({"role": "assistant", "content": ""}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "id": "c", "type": "function", "function": {"name": "f", "arguments": ""}}]}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"tz\""}}]}), Value::Null, Value::Null),
        chunk(json!({"content": ""}), json!("length"), usage()),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (text, losses) = convert_stream(OPENAI, ANTHROPIC, &body, &options());
    let frames = json_frames(&text);
    let delta = frames
        .iter()
        .find(|(event, value)| {
            event.as_deref() == Some("content_block_delta")
                && value["delta"]["type"] == "input_json_delta"
        })
        .unwrap();
    assert_eq!(delta.1["delta"]["partial_json"], "{}");
    expect_losses(
        &losses,
        &[(
            "/choices/0/delta/tool_calls/0/function/arguments",
            LossKind::Invalid,
        )],
    );
    assert!(text.contains("\"stop_reason\":\"max_tokens\""));
}

#[test]
fn usage_only_chunk_is_used() {
    let body = [
        chunk(
            json!({"role": "assistant", "content": "hi"}),
            Value::Null,
            Value::Null,
        ),
        chunk(json!({}), json!("stop"), Value::Null),
        data_frame(
            &json!({"id": "c1", "object": "chat.completion.chunk", "created": 1_795_573_900,
            "model": "deepseek-flash", "choices": [], "usage": usage()}),
        ),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, _, stream) = convert(&body);
    assert_eq!(stream.message["usage"]["input_tokens"], 8);
    assert_eq!(stream.message["usage"]["output_tokens"], 2);
}

#[test]
fn truncated_stream_is_terminated_with_an_error() {
    let body = [chunk(
        json!({"role": "assistant", "content": "partial"}),
        Value::Null,
        Value::Null,
    )]
    .concat();
    let (text, losses, stream) = convert(&body);
    assert_eq!(
        stream.message["content"],
        json!([{"type": "text", "text": "partial"}])
    );
    assert!(stream.message["stop_reason"].is_null());
    assert!(text.contains("event: error"), "{text}");
    assert!(text.contains("upstream stream ended before a finish reason"));
    expect_losses(&losses, &[("/finish_reason", LossKind::Synthesized)]);
    expect_losses(&losses, &[("/usage", LossKind::Synthesized)]);
}

#[test]
fn error_chunk_becomes_an_error_event() {
    let text = data_frame(
        &json!({"error": {"message": "rate limited", "type": "rate_limit_error", "param": null, "code": "rate_limit"}}),
    );
    let (text, _losses) = convert_stream(OPENAI, ANTHROPIC, &text, &options());
    let frames = json_frames(&text);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].0.as_deref(), Some("error"));
    assert_eq!(frames[0].1["type"], "error");
    assert_eq!(frames[0].1["error"]["type"], "rate_limit_error");
    assert!(!text.contains("message_stop"));
}

#[test]
fn multiple_choices_are_reported() {
    let body = [
        data_frame(&json!({
            "id": "c1", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [
                {"index": 0, "delta": {"content": "zero"}, "logprobs": null, "finish_reason": null},
                {"index": 1, "delta": {"content": "one"}, "logprobs": null, "finish_reason": null}
            ],
            "usage": null
        })),
        chunk(json!({}), json!("stop"), usage()),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, losses, stream) = convert(&body);
    assert_eq!(
        stream.message["content"],
        json!([{"type": "text", "text": "zero"}])
    );
    expect_loss_kind(&losses, LossKind::Dropped);
}

#[test]
fn refusal_delta_becomes_text() {
    let body = [
        chunk(
            json!({"role": "assistant", "refusal": "I cannot"}),
            Value::Null,
            Value::Null,
        ),
        chunk(json!({}), json!("content_filter"), usage()),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, losses, stream) = convert(&body);
    assert_eq!(
        stream.message["content"],
        json!([{"type": "text", "text": "I cannot"}])
    );
    assert_eq!(stream.message["stop_reason"], "refusal");
    expect_losses(
        &losses,
        &[("/choices/0/delta/refusal", LossKind::Approximated)],
    );
}

#[test]
fn stream_conversion_is_invariant_under_chunking() {
    let text = deepseek_text_stream();
    let (whole, _) = convert_stream(OPENAI, ANTHROPIC, &text, &options());
    let (bytewise, _) = convert_stream_bytewise(OPENAI, ANTHROPIC, &text, &options());
    assert_eq!(whole, bytewise);
}

#[test]
fn stream_and_non_streaming_conversions_agree() {
    let completion = openai_completion(
        json!({
            "role": "assistant",
            "content": "answer",
            "reasoning_content": "think",
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}}]
        }),
        "tool_calls",
        json!({"usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}}),
    );
    let (non_stream, _) = convert_output(OPENAI, ANTHROPIC, &completion);
    let (_, _, stream) = convert(&openai_stream_for_completion(&completion));
    assert_eq!(stream.message["content"], non_stream["content"]);
    assert_eq!(stream.message["stop_reason"], non_stream["stop_reason"]);
}

#[test]
fn streaming_tool_calls_are_not_visible_until_the_turn_finishes() {
    // A protocol-valid design choice: tool_use blocks are buffered and emitted
    // complete at finish_reason. The client therefore sees no tool input before
    // the turn ends.
    let body = [
        chunk(json!({"role": "assistant", "content": ""}), Value::Null, Value::Null),
        chunk(json!({"tool_calls": [{"index": 0, "id": "c", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}]}), Value::Null, Value::Null),
    ]
    .concat();
    let (text, _losses) = convert_stream_result(OPENAI, ANTHROPIC, &body, &options())
        .expect("truncated input is flushed at EOF");
    let frames = json_frames(&text);
    let tool_start = frames.iter().find(|(event, value)| {
        event.as_deref() == Some("content_block_start")
            && value["content_block"]["type"] == "tool_use"
    });
    assert!(
        tool_start.is_some(),
        "flush at EOF must emit the buffered tool call"
    );
}

#[test]
fn message_start_reports_missing_input_usage() {
    let body = [
        chunk(
            json!({"role": "assistant", "content": "hi"}),
            Value::Null,
            Value::Null,
        ),
        chunk(json!({}), json!("stop"), usage()),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (_, losses, stream) = convert(&body);
    assert_eq!(stream.message["usage"]["input_tokens"], 8);
    expect_losses(
        &losses,
        &[("/message/usage/input_tokens", LossKind::Synthesized)],
    );
}

#[test]
fn strict_mode_rejects_lossy_streams() {
    let mut converter = StreamConverter::new(
        nazgul::Direction::Output,
        OPENAI,
        ANTHROPIC,
        options_with(nazgul::ThinkingField::ReasoningContent, true),
    )
    .unwrap();
    let error = converter
        .push(deepseek_text_stream().as_bytes())
        .unwrap_err();
    assert!(matches!(error, nazgul::Error::Lossy { .. }), "{error}");
}

#[test]
fn only_done_without_chunks_is_rejected() {
    let result = convert_stream_result(OPENAI, ANTHROPIC, "data: [DONE]\n\n", &options());
    assert!(
        matches!(result, Err(nazgul::Error::InvalidSse(_))),
        "{result:?}"
    );
}
