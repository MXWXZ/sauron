//! Anthropic Messages SSE stream → OpenAI Chat Completions chunk stream.
//!
//! Every converted stream is checked against the official chunk grammar with a
//! strict reference client, and the accumulated message is compared with the
//! non-streaming conversion of the equivalent message.

mod support;

use nazgul::{LossKind, StreamConverter};
use serde_json::{Value, json};
use support::*;

fn convert(body: &str) -> (String, Vec<nazgul::Loss>, OpenAiStream) {
    let (text, losses) = convert_stream(ANTHROPIC, OPENAI, body, &options());
    let stream = validate_openai_stream(&text);
    (text, losses, stream)
}

/// Options matching an OpenAI client that requested
/// `stream_options.include_usage: true`.
fn start(usage: Value) -> (String, Value) {
    (
        "message_start".into(),
        json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
            "content": [], "stop_reason": null, "stop_sequence": null, "usage": usage
        }}),
    )
}

const USAGE_START: &str = r#"{"input_tokens": 10, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 0, "service_tier": "standard"}"#;

fn base_stream() -> Vec<(String, Value)> {
    vec![
        start(serde_json::from_str(USAGE_START).unwrap()),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ),
        ("ping".into(), json!({"type": "ping"})),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "message_delta".into(),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 2, "input_tokens": 10, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}),
        ),
        ("message_stop".into(), json!({"type": "message_stop"})),
    ]
}

fn events(events: &[(String, Value)]) -> String {
    events
        .iter()
        .map(|(event, data)| event_frame(event, data))
        .collect()
}

#[test]
fn text_stream_produces_a_valid_chunk_sequence() {
    let (text, losses) = convert_stream(
        ANTHROPIC,
        OPENAI,
        &events(&base_stream()),
        &include_usage_options(),
    );
    let stream = validate_openai_stream(&text);
    assert_eq!(stream.message["content"], "Hello");
    assert_eq!(stream.finish_reason.as_deref(), Some("stop"));
    assert_eq!(
        stream.usage,
        Some(json!({
            "prompt_tokens": 10,
            "completion_tokens": 2,
            "total_tokens": 12,
            "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0}
        }))
    );
    // The first chunk must carry the assistant role and an empty content string.
    assert_eq!(stream.chunks[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(stream.chunks[0]["choices"][0]["delta"]["content"], "");
    expect_losses(&losses, &[("/created", LossKind::Synthesized)]);
}

#[test]
fn usage_is_omitted_by_default() {
    // OpenAI only sends usage when the client requested
    // `stream_options.include_usage`; the default conversion must match that
    // shape (no usage field on any chunk, no usage-only chunk).
    let (_, losses, stream) = convert(&events(&base_stream()));
    assert_eq!(stream.usage, None);
    assert!(
        stream
            .chunks
            .iter()
            .all(|chunk| !chunk.as_object().unwrap().contains_key("usage")),
        "no chunk may carry a usage field by default"
    );
    assert!(
        stream
            .chunks
            .iter()
            .all(|chunk| !chunk["choices"].as_array().is_some_and(Vec::is_empty)),
        "no usage-only chunk may be emitted by default"
    );
    expect_no_losses(&losses, &["/usage"]);
}

#[test]
fn include_usage_emits_the_usage_only_chunk() {
    let (text, _losses) = convert_stream(
        ANTHROPIC,
        OPENAI,
        &events(&base_stream()),
        &include_usage_options(),
    );
    let stream = validate_openai_stream(&text);
    let last = stream.chunks.last().unwrap();
    assert_eq!(last["choices"], json!([]));
    assert_eq!(last["usage"]["prompt_tokens"], 10);
    assert_eq!(last["usage"]["completion_tokens"], 2);
    assert_eq!(last["usage"]["total_tokens"], 12);
    for chunk in &stream.chunks[..stream.chunks.len() - 1] {
        assert!(
            chunk.get("usage").is_some_and(Value::is_null),
            "regular chunks must carry usage: null when include_usage is requested"
        );
    }
}

#[test]
fn thinking_stream_becomes_reasoning_content() {
    let frames = vec![
        start(serde_json::from_str(USAGE_START).unwrap()),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "think"}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIG"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "answer"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 1}),
        ),
        (
            "message_delta".into(),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 2}}),
        ),
        ("message_stop".into(), json!({"type": "message_stop"})),
    ];
    let (_, losses, stream) = convert(&events(&frames));
    assert_eq!(stream.message["reasoning_content"], "think");
    assert_eq!(stream.message["content"], "answer");
    expect_losses(&losses, &[("/delta/signature", LossKind::Dropped)]);
}

#[test]
fn tool_use_stream_becomes_tool_call_chunks() {
    let stream_text = events(&[
        start(serde_json::from_str(USAGE_START).unwrap()),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": "checking"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {}}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"city\":"}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "\"SF\"}"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 1}),
        ),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_2", "name": "noop", "input": {}}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 2}),
        ),
        (
            "message_delta".into(),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": null}, "usage": {"output_tokens": 2}}),
        ),
        ("message_stop".into(), json!({"type": "message_stop"})),
    ]);
    let (_, losses, stream) = convert(&stream_text);
    assert_eq!(stream.message["content"], "checking");
    assert_eq!(
        stream.message["tool_calls"],
        json!([
            {"id": "toolu_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}},
            {"id": "toolu_2", "type": "function", "function": {"name": "noop", "arguments": "{}"}}
        ])
    );
    assert_eq!(stream.finish_reason.as_deref(), Some("tool_calls"));
    expect_losses(&losses, &[("/created", LossKind::Synthesized)]);
}

#[test]
fn citations_delta_is_reported_once_with_its_field_name() {
    let stream_text = events(&[
        start(serde_json::from_str(USAGE_START).unwrap()),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "answer "}}),
        ),
        (
            "content_block_delta".into(),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "citations_delta", "citation": {"type": "web_search_result_location", "url": "https://e", "title": "t", "encrypted_index": "x", "cited_text": "answer "}}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "message_delta".into(),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 1}}),
        ),
        ("message_stop".into(), json!({"type": "message_stop"})),
    ]);
    let (_, losses, stream) = convert(&stream_text);
    assert_eq!(stream.message["content"], "answer ");
    expect_losses(&losses, &[("/delta/citation", LossKind::Dropped)]);
    expect_no_losses(&losses, &["/delta/citations", "/delta/type"]);
}

#[test]
fn server_tool_blocks_are_reported_without_polluting_content() {
    let stream_text = events(&[
        start(serde_json::from_str(USAGE_START).unwrap()),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "server_tool_use", "id": "srv_1", "name": "web_search", "input": {"query": "q"}}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "web_search_tool_result", "tool_use_id": "srv_1", "content": []}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 1}),
        ),
        (
            "content_block_start".into(),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "text", "text": "answer"}}),
        ),
        (
            "content_block_stop".into(),
            json!({"type": "content_block_stop", "index": 2}),
        ),
        (
            "message_delta".into(),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 1}}),
        ),
        ("message_stop".into(), json!({"type": "message_stop"})),
    ]);
    let (_, losses, stream) = convert(&stream_text);
    assert_eq!(stream.message["content"], "answer");
    expect_losses(
        &losses,
        &[
            ("/content_block", LossKind::Dropped),
            ("/content_block", LossKind::Dropped),
        ],
    );
}

#[test]
fn stop_sequence_is_reported() {
    let mut frames = base_stream();
    frames[6].1 = json!({"type": "message_delta", "delta": {"stop_reason": "stop_sequence", "stop_sequence": "END"}, "usage": {"output_tokens": 2}});
    let (_, losses, stream) = convert(&events(&frames));
    assert_eq!(stream.finish_reason.as_deref(), Some("stop"));
    expect_losses(&losses, &[("/delta/stop_reason", LossKind::Approximated)]);
}

#[test]
fn error_event_becomes_an_openai_error_frame() {
    let (text, _losses) = convert_stream(
        ANTHROPIC,
        OPENAI,
        &event_frame(
            "error",
            &json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}}),
        ),
        &options(),
    );
    let frames = json_frames(&text);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].0, None);
    assert_eq!(frames[0].1["error"]["type"], "overloaded_error");
    assert_eq!(frames[0].1["error"]["message"], "busy");
    assert!(!text.contains("[DONE]"));
}

#[test]
fn unnamed_error_frame_is_forwarded() {
    // DeepSeek documents that a generation-start timeout can arrive as an
    // unnamed `data: {"error": {"message": ...}}` frame on the Anthropic stream.
    let (text, _losses) = convert_stream_result(
        ANTHROPIC,
        OPENAI,
        "data: {\"error\":{\"message\":\"Waiting for generation to start timed out\"}}\n\n",
        &options(),
    )
    .expect("an OpenAI-shaped error frame is already valid OpenAI output");
    let frames = json_frames(&text);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].1["error"]["message"],
        "Waiting for generation to start timed out"
    );
    assert!(!text.contains("[DONE]"));
}

#[test]
fn truncated_stream_is_terminated_with_an_error() {
    let mut frames = base_stream();
    frames.truncate(6); // no message_delta / message_stop
    let (text, losses) = convert_stream(ANTHROPIC, OPENAI, &events(&frames), &options());
    assert!(!text.contains("[DONE]"));
    let frames = json_frames(&text);
    let error = frames.last().expect("an error frame").1.clone();
    assert_eq!(error["error"]["type"], "api_error");
    assert_eq!(error["error"]["code"], "stream_truncated");
    expect_losses(&losses, &[("/message_stop", LossKind::Synthesized)]);
}

#[test]
fn multiple_message_deltas_use_the_last_stop_reason() {
    let mut frames = base_stream();
    frames.insert(6, ("message_delta".into(), json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens", "stop_sequence": null}, "usage": {"output_tokens": 1}})));
    let (_, _losses, stream) = convert(&events(&frames));
    assert_eq!(stream.finish_reason.as_deref(), Some("stop"));
}

#[test]
fn pings_and_comments_are_ignored() {
    let mut text = String::from(": keep-alive\n\n");
    text.push_str(&events(&base_stream()));
    let (_, losses, _stream) = convert(&text);
    expect_no_losses(&losses, &["/ping", "/delta/type"]);
}

#[test]
fn stream_conversion_is_invariant_under_chunking() {
    let text = events(&base_stream());
    let (whole, _) = convert_stream(ANTHROPIC, OPENAI, &text, &options());
    let (bytewise, _) = convert_stream_bytewise(ANTHROPIC, OPENAI, &text, &options());
    assert_eq!(whole, bytewise);
}

#[test]
fn stream_and_non_streaming_conversions_agree() {
    let message = anthropic_message(
        json!([
            {"type": "thinking", "thinking": "reason", "signature": "sig"},
            {"type": "text", "text": "answer"},
            {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF"}}
        ]),
        "tool_use",
        json!({"usage": {"input_tokens": 10, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 5, "service_tier": "standard"}}),
    );
    let (non_stream, _) = convert_output(ANTHROPIC, OPENAI, &message);
    let (_, _, stream) = convert(&anthropic_stream_for_message(&message));
    assert_eq!(
        stream.message, non_stream["choices"][0]["message"],
        "streamed and non-streaming conversions must agree"
    );
}

#[test]
fn strict_mode_rejects_lossy_streams() {
    let mut frames = base_stream();
    frames[1].1 = json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}});
    let mut converter = StreamConverter::new(
        nazgul::Direction::Output,
        ANTHROPIC,
        OPENAI,
        options_with(nazgul::ThinkingField::ReasoningContent, true),
    )
    .unwrap();
    let error = converter.push(events(&frames).as_bytes()).unwrap_err();
    assert!(matches!(error, nazgul::Error::Lossy { .. }), "{error}");
}

#[test]
fn events_after_message_stop_are_ignored() {
    let mut frames = base_stream();
    frames.push(("content_block_start".into(), json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": "late"}})));
    let (_, _, stream) = convert(&events(&frames));
    assert_eq!(stream.message["content"], "Hello");
}

#[test]
fn multiple_text_blocks_are_reported() {
    // Two Anthropic text blocks become one continuous OpenAI text stream; the
    // block boundary is information that is lost and must be reported.
    let message = anthropic_message(
        json!([
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"}
        ]),
        "end_turn",
        json!({}),
    );
    let (_, losses, stream) = convert(&anthropic_stream_for_message(&message));
    assert_eq!(stream.message["content"], "ab");
    expect_losses(&losses, &[("/content_block", LossKind::Approximated)]);
}

#[test]
fn duplicate_message_start_is_ignored_with_a_loss() {
    let mut frames = base_stream();
    let duplicate = frames[0].clone();
    frames.insert(1, duplicate);
    let (_, losses, stream) = convert(&events(&frames));
    assert_eq!(stream.message["content"], "Hello");
    expect_losses(&losses, &[("/message_start", LossKind::Dropped)]);
}
