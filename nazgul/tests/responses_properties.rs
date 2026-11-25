//! Property and wire-format tests for the OpenAI Responses conversions.
//!
//! The validators follow the official OpenAI and Anthropic Python SDK type
//! surfaces, reproduced here as the independent wire validators in `support`.
//! On top of those validators this file checks properties that a single valid
//! payload cannot reveal: stream chunking and framing invariance, strict-mode
//! loss equivalence, and the documented [`nazgul::Loss::path`] contract (a JSON
//! Pointer into the source document).

mod support;

use std::collections::HashSet;

use nazgul::{
    ConversionOptions, Direction, Error, LossKind, StreamConverter, convert_with_options,
};
use serde_json::{Value, json};
use support::*;

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

fn sse(events: &[(&str, Value)]) -> String {
    let mut body = String::new();
    for (event, data) in events {
        body.push_str("event: ");
        body.push_str(event);
        body.push_str("\ndata: ");
        body.push_str(&data.to_string());
        body.push_str("\n\n");
    }
    body
}

/// Resolve an RFC 6901 JSON Pointer used by [`nazgul::Loss::path`].
fn pointer_resolves(document: &Value, pointer: &str) -> bool {
    if pointer.is_empty() {
        return true;
    }
    let Some(pointer) = pointer.strip_prefix('/') else {
        return false;
    };
    let mut node = document;
    for raw in pointer.split('/') {
        let token = raw.replace("~1", "/").replace("~0", "~");
        match node {
            Value::Object(map) => match map.get(&token) {
                Some(next) => node = next,
                None => return false,
            },
            Value::Array(items) => match token.parse::<usize>() {
                Ok(index) if index < items.len() => node = &items[index],
                _ => return false,
            },
            _ => return false,
        }
    }
    true
}

fn loss_set(losses: &[nazgul::Loss]) -> HashSet<(String, LossKind, String)> {
    losses
        .iter()
        .map(|loss| (loss.path.clone(), loss.kind, loss.description.clone()))
        .collect()
}

fn assert_loss_path_source(losses: &[nazgul::Loss], source: &Value, path: &str, kind: LossKind) {
    assert!(
        has_loss(losses, path, kind),
        "expected a {kind:?} loss at source pointer `{path}`; got: {}",
        describe_losses(losses)
    );
    assert!(
        pointer_resolves(source, path),
        "loss path `{path}` does not resolve in the source document"
    );
}

// ---------------------------------------------------------------------------
// A valid `response.failed` SSE event must convert to a target error frame.
// ---------------------------------------------------------------------------

fn failed_stream() -> String {
    let created = json!({
        "type": "response.created",
        "sequence_number": 0,
        "response": {
            "id": "resp_failed",
            "object": "response",
            "created_at": 1_700_000_000,
            "status": "in_progress",
            "error": null,
            "incomplete_details": null,
            "instructions": null,
            "max_output_tokens": null,
            "model": "gpt-5.5",
            "output": [],
            "parallel_tool_calls": true,
            "tool_choice": "auto",
            "tools": [],
            "temperature": 1.0,
            "top_p": 1.0,
            "truncation": "disabled",
            "metadata": {},
            "usage": null
        }
    });
    let failed = json!({
        "type": "response.failed",
        "sequence_number": 1,
        "response": {
            "id": "resp_failed",
            "object": "response",
            "created_at": 1_700_000_000,
            "status": "failed",
            "error": {"code": "server_error", "message": "boom"},
            "incomplete_details": null,
            "instructions": null,
            "max_output_tokens": null,
            "model": "gpt-5.5",
            "output": [],
            "parallel_tool_calls": true,
            "tool_choice": "auto",
            "tools": [],
            "temperature": 1.0,
            "top_p": 1.0,
            "truncation": "disabled",
            "metadata": {},
            "usage": null
        }
    });
    sse(&[("response.created", created), ("response.failed", failed)])
}

#[test]
fn valid_failed_response_stream_event_converts_to_an_error_frame() {
    // `response.failed` is an official `ResponseStreamEvent`; per the OpenAI
    // streaming reference the terminal `response` object carries
    // `error: {code, message}`. Converting a failed stream must surface that
    // error, not fail while parsing the event.
    let body = failed_stream();
    for target in [OPENAI, ANTHROPIC] {
        let converted = convert_stream_result(RESPONSES, target, &body, &options());
        let (output, _) = converted.unwrap_or_else(|error| {
            panic!(
                "a valid Responses `response.failed` event must convert to {target}; got {error:?}"
            )
        });
        assert!(
            output.contains("\"error\"") || output.contains("error"),
            "the converted stream must carry the failure: {output:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Loss paths must resolve in the source document and use source field names.
// ---------------------------------------------------------------------------

fn minimal_responses_response(extra: Value) -> Value {
    let mut value = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1_700_000_000,
        "status": "completed",
        "error": null,
        "incomplete_details": null,
        "instructions": null,
        "max_output_tokens": null,
        "model": "gpt-5.5",
        "output": [
            {
                "type": "message",
                "id": "msg_0",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "ok", "annotations": []}]
            }
        ],
        "parallel_tool_calls": true,
        "tool_choice": "auto",
        "tools": [],
        "temperature": 1.0,
        "top_p": 1.0,
        "truncation": "disabled",
        "usage": null
    });
    if let (Some(target), Some(source)) = (value.as_object_mut(), extra.as_object()) {
        for (key, item) in source {
            target.insert(key.clone(), item.clone());
        }
    }
    value
}

#[test]
fn creation_timestamp_loss_path_points_at_created_at() {
    let source = minimal_responses_response(json!({}));
    let (_, losses) = convert_output(RESPONSES, ANTHROPIC, &source);
    assert_loss_path_source(&losses, &source, "/created_at", LossKind::Dropped);
}

#[test]
fn cache_write_retention_loss_path_points_at_input_token_details() {
    let source = minimal_responses_response(json!({
        "usage": {
            "input_tokens": 10,
            "input_tokens_details": {
                "cached_tokens": 0,
                "cache_write_tokens": 5,
                "cache_write_tokens_details": {"ttl_30m_tokens": 5, "ttl_12h_tokens": 0}
            },
            "output_tokens": 1,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 11
        }
    }));
    let expected = "/usage/input_tokens_details/cache_write_tokens_details";
    for target in [OPENAI, ANTHROPIC] {
        let (_, losses) = convert_output(RESPONSES, target, &source);
        assert_loss_path_source(&losses, &source, expected, LossKind::Dropped);
    }
}

#[test]
fn chat_usage_detail_loss_paths_keep_chat_field_names() {
    let source = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": "gpt-5.5",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "ok"},
            "finish_reason": "stop",
            "logprobs": null
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 2,
            "total_tokens": 12,
            "prompt_tokens_details": {"audio_tokens": 3},
            "completion_tokens_details": {
                "audio_tokens": 4,
                "accepted_prediction_tokens": 1,
                "rejected_prediction_tokens": 2
            }
        }
    });
    let (_, losses) = convert_output(OPENAI, RESPONSES, &source);
    for path in [
        "/usage/prompt_tokens_details/audio_tokens",
        "/usage/completion_tokens_details/audio_tokens",
        "/usage/completion_tokens_details/accepted_prediction_tokens",
        "/usage/completion_tokens_details/rejected_prediction_tokens",
    ] {
        assert_loss_path_source(&losses, &source, path, LossKind::Dropped);
    }
}

#[test]
fn image_detail_loss_path_points_at_the_responses_detail_field() {
    let source = json!({
        "model": "gpt-5.5",
        "input": [{
            "role": "user",
            "content": [{
                "type": "input_image",
                "image_url": "https://example.com/cat.png",
                "detail": "high"
            }]
        }]
    });
    let (_, losses) = convert_input(RESPONSES, ANTHROPIC, &source);
    assert_loss_path_source(
        &losses,
        &source,
        "/input/0/content/0/detail",
        LossKind::Dropped,
    );
}

#[test]
fn reasoning_content_loss_path_points_at_the_reasoning_output_item() {
    let source = minimal_responses_response(json!({
        "output": [
            {
                "type": "reasoning",
                "id": "rs_0",
                "summary": [{"type": "summary_text", "text": "thinking"}],
                "status": "completed"
            },
            {
                "type": "message",
                "id": "msg_0",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "ok", "annotations": []}]
            }
        ]
    }));
    let (_, losses) = convert_output(RESPONSES, OPENAI, &source);
    assert_loss_path_source(&losses, &source, "/output/0", LossKind::Approximated);
}

// ---------------------------------------------------------------------------
// Passing properties
// ---------------------------------------------------------------------------

fn responses_stream() -> String {
    let response = json!({
        "id": "resp_stream_1",
        "object": "response",
        "created_at": 1_700_000_000,
        "status": "in_progress",
        "error": null,
        "incomplete_details": null,
        "instructions": null,
        "max_output_tokens": null,
        "model": "gpt-5.5",
        "output": [],
        "parallel_tool_calls": true,
        "tool_choice": "auto",
        "tools": [],
        "temperature": 1.0,
        "top_p": 1.0,
        "truncation": "disabled",
        "metadata": {},
        "usage": null
    });
    let empty_message = json!({
        "type": "message", "id": "msg_0", "role": "assistant",
        "status": "in_progress", "content": []
    });
    let done_message = json!({
        "type": "message", "id": "msg_0", "role": "assistant",
        "status": "completed",
        "content": [{"type": "output_text", "text": "hi", "annotations": []}]
    });
    sse(&[
        (
            "response.created",
            json!({"type": "response.created", "sequence_number": 0, "response": response}),
        ),
        (
            "response.in_progress",
            json!({"type": "response.in_progress", "sequence_number": 1, "response": response}),
        ),
        (
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 2, "output_index": 0, "item": empty_message}),
        ),
        (
            "response.content_part.added",
            json!({"type": "response.content_part.added", "sequence_number": 3, "item_id": "msg_0", "output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}}),
        ),
        (
            "response.output_text.delta",
            json!({"type": "response.output_text.delta", "sequence_number": 4, "item_id": "msg_0", "output_index": 0, "content_index": 0, "delta": "hi", "logprobs": []}),
        ),
        (
            "response.output_text.done",
            json!({"type": "response.output_text.done", "sequence_number": 5, "item_id": "msg_0", "output_index": 0, "content_index": 0, "text": "hi", "logprobs": []}),
        ),
        (
            "response.content_part.done",
            json!({"type": "response.content_part.done", "sequence_number": 6, "item_id": "msg_0", "output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": "hi", "annotations": []}}),
        ),
        (
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 7, "output_index": 0, "item": done_message}),
        ),
        (
            "response.completed",
            json!({
                "type": "response.completed",
                "sequence_number": 8,
                "response": {
                    "id": "resp_stream_1", "object": "response", "created_at": 1_700_000_000,
                    "status": "completed", "error": null, "incomplete_details": null,
                    "instructions": null, "max_output_tokens": null, "model": "gpt-5.5",
                    "output": [done_message], "parallel_tool_calls": true,
                    "tool_choice": "auto", "tools": [], "temperature": 1.0, "top_p": 1.0,
                    "truncation": "disabled", "metadata": {},
                    "usage": {
                        "input_tokens": 3, "input_tokens_details": {"cached_tokens": 0},
                        "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0},
                        "total_tokens": 4
                    }
                }
            }),
        ),
    ])
}

fn chat_stream() -> String {
    let mut body = String::new();
    for chunk in [
        json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "gpt-5.5", "choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": null}]}),
        json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "gpt-5.5", "choices": [{"index": 0, "delta": {"content": "hi"}, "finish_reason": null}]}),
        json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "gpt-5.5", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
        json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "gpt-5.5", "choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}}),
    ] {
        body.push_str(&data_frame(&chunk));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn anthropic_stream() -> String {
    sse(&[
        (
            "message_start",
            json!({"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-sonnet-4-5", "content": [], "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 3, "output_tokens": 1}}}),
        ),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "hi"}}),
        ),
        (
            "content_block_stop",
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 1}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ])
}

#[test]
fn responses_stream_conversion_is_chunking_and_framing_invariant() {
    let directions = [
        (RESPONSES, OPENAI, responses_stream()),
        (RESPONSES, ANTHROPIC, responses_stream()),
        (OPENAI, RESPONSES, chat_stream()),
        (ANTHROPIC, RESPONSES, anthropic_stream()),
    ];
    for (from, to, body) in directions {
        let (whole, _) = convert_stream(from, to, &body, &options());
        for size in [1usize, 2, 3, 7] {
            let mut chunked = String::new();
            let mut converter =
                StreamConverter::new(Direction::Output, from, to, options()).expect("converter");
            for chunk in body.as_bytes().chunks(size) {
                chunked.push_str(&converter.push(chunk).expect("chunked push"));
            }
            chunked.push_str(&converter.finish().expect("chunked finish"));
            assert_eq!(
                chunked, whole,
                "{from}->{to}: {size}-byte chunking changed the stream"
            );
            assert!(
                converter.finish().expect("second finish").is_empty(),
                "{from}->{to}: finish() is not idempotent"
            );
        }
        let crlf = body.replace('\n', "\r\n");
        let (crlf_output, _) = convert_stream(from, to, &crlf, &options());
        assert_eq!(
            crlf_output, whole,
            "{from}->{to}: CRLF framing changed the stream"
        );
    }
}

#[test]
fn strict_mode_matches_the_non_strict_loss_set() {
    let lossy_source = minimal_responses_response(json!({}));
    let non_strict = convert_with_options(
        Direction::Output,
        RESPONSES,
        ANTHROPIC,
        &lossy_source.to_string(),
        &options(),
    )
    .expect("non-strict conversion");
    assert!(!non_strict.losses.is_empty());
    let strict = ConversionOptions {
        strict: true,
        ..options()
    };
    let error = convert_with_options(
        Direction::Output,
        RESPONSES,
        ANTHROPIC,
        &lossy_source.to_string(),
        &strict,
    )
    .expect_err("strict mode must reject a lossy conversion");
    match error {
        Error::Lossy { losses } => {
            let expected = loss_set(&non_strict.losses);
            assert_eq!(
                loss_set(&losses),
                expected,
                "strict mode reported a different loss set"
            );
        }
        other => panic!("expected Error::Lossy, got {other:?}"),
    }

    let lossless = json!({"model": "gpt-5.5", "messages": [{"role": "user", "content": "hi"}]});
    let output = convert_with_options(
        Direction::Input,
        OPENAI,
        RESPONSES,
        &lossless.to_string(),
        &options(),
    )
    .expect("lossless conversion");
    assert!(
        output.losses.is_empty(),
        "a fully representable Chat request must not report losses: {}",
        describe_losses(&output.losses)
    );
    assert!(
        convert_with_options(
            Direction::Input,
            OPENAI,
            RESPONSES,
            &lossless.to_string(),
            &strict
        )
        .is_ok(),
        "strict mode must accept a lossless conversion"
    );
}

#[test]
fn sdk_shaped_rich_payloads_produce_valid_targets() {
    let responses_request = json!({
        "model": "gpt-5.5",
        "instructions": "Be precise.",
        "input": [
            {"role": "user", "content": [
                {"type": "input_text", "text": "Weather in Paris?"},
                {"type": "input_image", "image_url": "https://example.com/cat.png", "detail": "high"}
            ]},
            {"type": "function_call", "call_id": "call_1", "name": "get_weather", "arguments": "{\"city\":\"Paris\"}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "{\"temperature_c\":20}"}
        ],
        "max_output_tokens": 1024,
        "temperature": 0.7,
        "top_p": 0.9,
        "tools": [{
            "type": "function",
            "name": "get_weather",
            "description": "Weather lookup.",
            "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            "strict": true
        }],
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "reasoning": {"effort": "medium", "summary": "auto"},
        "text": {"format": {"type": "json_schema", "name": "answer", "schema": {"type": "object"}, "strict": true}},
        "metadata": {"trace": "trace-1"},
        "store": false
    });
    let responses_response = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1_700_000_000,
        "status": "completed",
        "error": null,
        "incomplete_details": null,
        "instructions": null,
        "max_output_tokens": null,
        "model": "gpt-5.5",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_0",
                "summary": [{"type": "summary_text", "text": "Call the tool."}],
                "status": "completed"
            },
            {
                "type": "message",
                "id": "msg_0",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "Let me check.", "annotations": []}]
            },
            {
                "type": "function_call",
                "id": "fc_0",
                "call_id": "call_1",
                "name": "get_weather",
                "arguments": "{\"city\":\"Paris\"}",
                "status": "completed"
            }
        ],
        "parallel_tool_calls": true,
        "tool_choice": "auto",
        "tools": [],
        "temperature": 1.0,
        "top_p": 1.0,
        "truncation": "disabled",
        "usage": {
            "input_tokens": 10,
            "input_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 0},
            "output_tokens": 5,
            "output_tokens_details": {"reasoning_tokens": 1},
            "total_tokens": 15
        },
        "metadata": {"trace": "trace-1"}
    });
    let chat_request = json!({
        "model": "gpt-5.5",
        "messages": [
            {"role": "system", "content": "Be precise."},
            {"role": "user", "content": [{"type": "text", "text": "Weather in Paris?"}]},
            {"role": "assistant", "content": "Let me check.", "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Paris\"}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "{\"temperature_c\":20}"}
        ],
        "max_completion_tokens": 1024,
        "temperature": 0.7,
        "top_p": 0.9,
        "tools": [{"type": "function", "function": {
            "name": "get_weather", "parameters": {"type": "object"}, "strict": true
        }}],
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "response_format": {"type": "json_schema", "json_schema": {"name": "answer", "schema": {"type": "object"}, "strict": true}},
        "reasoning_effort": "medium",
        "store": false
    });
    let chat_response = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": "gpt-5.5",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Let me check."},
            "finish_reason": "stop",
            "logprobs": null
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    });
    let anthropic_request = json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 1024,
        "messages": [
            {"role": "user", "content": "Hi"},
            {"role": "assistant", "content": "Hello"},
            {"role": "user", "content": "Bye"}
        ],
        "temperature": 0.5
    });
    let anthropic_response = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-4-5",
        "content": [{"type": "text", "text": "Hello"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 3, "output_tokens": 1}
    });

    let (chat_from_responses, _) = convert_input(RESPONSES, OPENAI, &responses_request);
    validate_openai_request(&chat_from_responses);
    let (anthropic_from_responses, _) = convert_input(RESPONSES, ANTHROPIC, &responses_request);
    validate_anthropic_request(&anthropic_from_responses);
    let (responses_from_chat, _) = convert_input(OPENAI, RESPONSES, &chat_request);
    responses::validate_responses_request(&responses_from_chat);
    let (responses_from_anthropic, _) = convert_input(ANTHROPIC, RESPONSES, &anthropic_request);
    responses::validate_responses_request(&responses_from_anthropic);

    let (chat_from_responses, _) = convert_output(RESPONSES, OPENAI, &responses_response);
    validate_openai_completion(&chat_from_responses);
    let (anthropic_from_responses, _) = convert_output(RESPONSES, ANTHROPIC, &responses_response);
    validate_anthropic_message(&anthropic_from_responses);
    let (responses_from_chat, _) = convert_output(OPENAI, RESPONSES, &chat_response);
    responses::validate_responses_response(&responses_from_chat);
    let (responses_from_anthropic, _) = convert_output(ANTHROPIC, RESPONSES, &anthropic_response);
    responses::validate_responses_response(&responses_from_anthropic);
}

#[test]
fn responses_request_chat_middle_format_reaches_a_fixpoint() {
    let source = json!({"model": "gpt-5.5", "input": "Hello"});
    let first = convert_input(RESPONSES, OPENAI, &source).0;
    let back = convert_input(OPENAI, RESPONSES, &first).0;
    let second = convert_input(RESPONSES, OPENAI, &back).0;
    assert_eq!(
        first, second,
        "Responses->Chat->Responses->Chat is not stable: {first} vs {second}"
    );
}

#[test]
fn chat_request_without_store_keeps_responses_storage_semantics() {
    let source = json!({"model": "gpt-5.5", "messages": [{"role": "user", "content": "hi"}]});
    let (target, _) = convert_input(OPENAI, RESPONSES, &source);
    assert_eq!(
        target.get("store"),
        Some(&Value::Bool(false)),
        "Chat Completions defaults to `store: false`, so the Responses request must opt out explicitly"
    );
    let responses_source = json!({"model": "gpt-5.5", "input": "hi"});
    let (target, _) = convert_input(RESPONSES, OPENAI, &responses_source);
    assert_eq!(
        target.get("store"),
        Some(&Value::Bool(true)),
        "Responses defaults to `store: true`, so the Chat request must opt in explicitly"
    );
}

#[test]
fn response_output_validation_shape_is_stable_for_empty_contents() {
    // A completed Responses response with no output must stay valid when
    // converted to Chat (empty assistant message) and back.
    let source = minimal_responses_response(json!({"output": []}));
    let (chat, _) = convert_output(RESPONSES, OPENAI, &source);
    validate_openai_completion(&chat);
    let (back, _) = convert_output(OPENAI, RESPONSES, &chat);
    responses::validate_responses_response(&back);
}
