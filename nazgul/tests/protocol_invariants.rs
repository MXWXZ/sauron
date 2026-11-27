//! Cross-protocol invariants that must hold for every conversion path.
//!
//! These tests are offline: they exercise the public facade with synthetic
//! wire payloads and assert target-protocol validity plus loss reporting.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn chat_completion(message: Value, finish: &str) -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{"index": 0, "message": message, "finish_reason": finish, "logprobs": null}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    })
}

fn anthropic_message(content: Value, stop: &str) -> Value {
    json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": content,
        "stop_reason": stop,
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    })
}

fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

#[test]
fn stop_reason_is_reconciled_with_tool_content() {
    let tool_call = json!([{
        "id": "call_1",
        "type": "function",
        "function": {"name": "f", "arguments": "{}"}
    }]);
    let (body, losses) = convert_output(
        OPENAI,
        ANTHROPIC,
        &chat_completion(
            json!({"role": "assistant", "content": null, "tool_calls": tool_call}),
            "stop",
        ),
    );
    assert_eq!(body["stop_reason"], "tool_use");
    assert!(has_loss(
        &losses,
        "/choices/0/finish_reason",
        LossKind::Approximated
    ));

    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &anthropic_message(
            json!([{"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}]),
            "end_turn",
        ),
    );
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert!(has_loss(&losses, "/stop_reason", LossKind::Approximated));

    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &anthropic_message(json!([text_block("done")]), "tool_use"),
    );
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert!(has_loss(&losses, "/stop_reason", LossKind::Approximated));

    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}],
            "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }),
    );
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert!(has_loss(&losses, "/stop_reason", LossKind::Synthesized));

    let (body, losses) = convert_output(
        OPENAI,
        ANTHROPIC,
        &json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": null, "message": {
                "role": "assistant", "content": null,
                "tool_calls": [{"id": "call_1", "type": "function",
                    "function": {"name": "f", "arguments": "{}"}}]
            }}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert_eq!(body["stop_reason"], "tool_use");
    assert!(has_loss(
        &losses,
        "/choices/0/finish_reason",
        LossKind::Synthesized
    ));

    let chat_stream = format!(
        "{}{}{}",
        data_frame(&json!({
            "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {"tool_calls": [{
                "index": 0, "id": "call_1", "type": "function",
                "function": {"name": "f", "arguments": "{}"}
            }]}, "finish_reason": null, "logprobs": null}]
        })),
        data_frame(&json!({
            "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop", "logprobs": null}]
        })),
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, ANTHROPIC, &chat_stream, &options());
    assert!(output.contains("\"stop_reason\":\"tool_use\""), "{output}");
    assert!(has_loss(
        &losses,
        "/choices/0/finish_reason",
        LossKind::Approximated
    ));

    let anthropic_stream = format!(
        "{}{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 0}
            }})
        ),
        event_frame(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}})
        ),
        event_frame(
            "message_delta",
            &json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 1}})
        ),
        event_frame("message_stop", &json!({"type": "message_stop"}))
    );
    let (output, losses) = convert_stream(ANTHROPIC, OPENAI, &anthropic_stream, &options());
    assert!(
        output.contains("\"finish_reason\":\"tool_calls\""),
        "{output}"
    );
    assert!(has_loss(
        &losses,
        "/delta/stop_reason",
        LossKind::Approximated
    ));
}

#[test]
fn responses_usage_details_are_synthesized_with_losses() {
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &chat_completion(json!({"role": "assistant", "content": "hi"}), "stop"),
    );
    assert_eq!(body["usage"]["input_tokens_details"]["cached_tokens"], 0);
    assert_eq!(
        body["usage"]["input_tokens_details"]["cache_write_tokens"],
        0
    );
    assert_eq!(
        body["usage"]["output_tokens_details"]["reasoning_tokens"],
        0
    );
    for path in [
        "/usage/input_tokens_details/cached_tokens",
        "/usage/input_tokens_details/cache_write_tokens",
        "/usage/output_tokens_details/reasoning_tokens",
    ] {
        assert!(
            has_loss(&losses, path, LossKind::Synthesized),
            "missing synthesized loss at {path}: {}",
            describe_losses(&losses)
        );
    }

    let (body, losses) = convert_output(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
            "content": [
                {"type": "thinking", "thinking": "reason", "signature": "sig"},
                {"type": "text", "text": "hi"}
            ],
            "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 10, "output_tokens": 5}
        }),
    );
    assert_eq!(
        body["usage"]["output_tokens_details"]["reasoning_tokens"],
        0
    );
    assert!(has_loss(
        &losses,
        "/usage/output_tokens_details/reasoning_tokens",
        LossKind::Synthesized
    ));

    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "text", "text": "hi"}],
            "stop_reason": "end_turn", "stop_sequence": null
        }),
    );
    assert_eq!(body["usage"]["prompt_tokens"], 0);
    assert_eq!(body["usage"]["completion_tokens"], 0);
    assert!(has_loss(&losses, "/usage", LossKind::Synthesized));
}

#[test]
fn error_bodies_use_the_dialect_fallback_chain() {
    let numeric_code = json!({
        "error": {"message": "missing", "type": "NotFoundError", "param": "model", "code": 404}
    });
    let (body, losses) = convert_output(OPENAI, ANTHROPIC, &numeric_code);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "api_error");
    assert!(has_loss(&losses, "/error/code", LossKind::Approximated));

    let flat_numeric = json!({"request_id": "r1", "code": 400, "message": "boom"});
    let (body, losses) = convert_output(OPENAI, RESPONSES, &flat_numeric);
    assert_eq!(body["error"]["code"], "400");
    assert_eq!(body["error"]["type"], "400");
    assert!(
        losses
            .iter()
            .filter(|loss| loss.path == "/code" && loss.kind == LossKind::Approximated)
            .count()
            >= 2,
        "{}",
        describe_losses(&losses)
    );

    let typeless_chat = format!(
        "{}{}",
        data_frame(&json!({"error": {"message": "boom", "code": "x"}})),
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, ANTHROPIC, &typeless_chat, &options());
    assert!(output.contains("event: error"), "{output}");
    assert!(output.contains("\"type\":\"error\""), "{output}");

    let flat_anthropic = event_frame("error", &json!({"code": "x", "message": "boom"}));
    let (output, _) = convert_stream(ANTHROPIC, OPENAI, &flat_anthropic, &options());
    assert!(output.contains("\"error\""), "{output}");
    assert!(output.contains("\"message\":\"boom\""), "{output}");

    let error_event = json!({
        "type": "error", "code": "server_error", "message": "boom",
        "param": null, "sequence_number": 1
    });
    let (body, _) = convert_output(RESPONSES, OPENAI, &error_event);
    assert_eq!(body["error"]["code"], "server_error");
    assert_eq!(body["error"]["message"], "boom");
}

#[test]
fn anthropic_requests_enforce_target_invariants() {
    let duplicate_results = json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [{
                "id": "c", "type": "function", "function": {"name": "f", "arguments": "{}"}
            }]},
            {"role": "tool", "tool_call_id": "c", "content": "r1"},
            {"role": "tool", "tool_call_id": "c", "content": "r2"}
        ]
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &duplicate_results);
    let results: Vec<&Value> = body["messages"][2]["content"]
        .as_array()
        .expect("tool result content")
        .iter()
        .filter(|block| block["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 1, "{body}");
    assert_eq!(
        results[0]["content"]
            .as_array()
            .expect("merged content")
            .len(),
        2
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated && loss.path == "/messages/3")
    );

    let duplicate_ids = json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "c", "type": "function", "function": {"name": "f", "arguments": "{}"}},
                {"id": "c", "type": "function", "function": {"name": "g", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "c", "content": "r"}
        ]
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &duplicate_ids);
    assert_eq!(body["messages"][1]["content"].as_array().unwrap().len(), 1);
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/messages/1/tool_calls/1")
    );

    let duplicate_names = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "q"}],
        "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
        "functions": [{"name": "f", "parameters": {"type": "object"}}]
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &duplicate_names);
    assert_eq!(body["tools"].as_array().expect("tools").len(), 1);
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/functions/0")
    );

    let (body, losses) = convert_input(OPENAI, RESPONSES, &duplicate_names);
    assert_eq!(body["tools"].as_array().expect("tools").len(), 1);
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/functions/0")
    );

    let empty_assistant = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "u"}, {"role": "assistant", "content": ""}]
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &empty_assistant);
    assert_eq!(body["messages"].as_array().expect("messages").len(), 1);
    assert!(has_loss(&losses, "/messages/1", LossKind::Dropped));
    assert!(!body.to_string().contains("\"text\":\" \""));

    let zero_limit = json!({
        "model": "m", "messages": [{"role": "user", "content": "u"}], "max_tokens": 0
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &zero_limit);
    assert_eq!(body["max_tokens"], 1);
    assert!(has_loss(&losses, "/max_tokens", LossKind::Invalid));
}

#[test]
fn included_stream_usage_is_always_emitted() {
    let stream = format!(
        "{}{}{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [], "stop_reason": null, "stop_sequence": null
            }})
        ),
        event_frame(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}})
        ),
        event_frame(
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "hi"}})
        ),
        event_frame(
            "message_delta",
            &json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null}})
        ),
        event_frame("message_stop", &json!({"type": "message_stop"}))
    );
    let (output, losses) = convert_stream(ANTHROPIC, OPENAI, &stream, &include_usage_options());
    let frames = json_frames_without_done(&output);
    let usage = frames
        .iter()
        .find_map(|(_, value)| {
            (value["choices"].as_array().is_some_and(Vec::is_empty))
                .then(|| value.get("usage").cloned())
                .flatten()
        })
        .expect("final usage-only chunk");
    assert_eq!(usage["prompt_tokens"], 0);
    assert_eq!(usage["completion_tokens"], 0);
    assert_eq!(usage["total_tokens"], 0);
    assert!(has_loss(&losses, "/usage", LossKind::Synthesized));
}

#[test]
fn responses_stream_startup_preserves_identity_and_role() {
    let terminal_only = event_frame(
        "response.completed",
        &json!({"type": "response.completed", "response": {
            "id": "r", "object": "response", "created_at": 1, "model": "m",
            "status": "completed",
            "output": [{"id": "msg_1", "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "hi", "annotations": []}]}],
            "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
        }}),
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, &terminal_only, &options());
    let frames = json_frames_without_done(&output);
    let first = &frames[0].1;
    assert_eq!(first["id"], "r");
    assert_eq!(first["model"], "m");
    assert_eq!(first["created"], 1);
    assert_eq!(first["choices"][0]["delta"]["role"], "assistant");

    let unknown_first = format!(
        "{}{}{}{}",
        event_frame(
            "response.mystery",
            &json!({"type": "response.mystery", "sequence_number": 0})
        ),
        event_frame(
            "response.created",
            &json!({"type": "response.created", "response": {
                "id": "r2", "object": "response", "created_at": 2, "model": "m2",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "response": {
                "id": "r2", "object": "response", "created_at": 2, "model": "m2",
                "status": "completed", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        ),
        ""
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, &unknown_first, &options());
    let frames = json_frames_without_done(&output);
    assert_eq!(frames[0].1["id"], "r2");
    assert_eq!(frames[0].1["model"], "m2");
    assert_eq!(frames[0].1["created"], 2);
    assert_eq!(frames[0].1["choices"][0]["delta"]["role"], "assistant");
}

#[test]
fn late_tool_argument_deltas_are_ignored() {
    let responses_stream = format!(
        "{}{}{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.output_item.added",
            &json!({"type": "response.output_item.added", "output_index": 0,
                "item": {"id": "fc_1", "type": "function_call", "call_id": "call_1",
                    "name": "f", "arguments": ""}})
        ),
        event_frame(
            "response.output_item.done",
            &json!({"type": "response.output_item.done", "output_index": 0,
                "item": {"id": "fc_1", "type": "function_call", "call_id": "call_1",
                    "name": "f", "arguments": "{\"a\":1}"}})
        ),
        event_frame(
            "response.function_call_arguments.delta",
            &json!({"type": "response.function_call_arguments.delta",
                "output_index": 0, "delta": "EXTRA"})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        )
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, &responses_stream, &options());
    let frames = json_frames_without_done(&output);
    let arguments: String = frames
        .iter()
        .filter_map(|(_, value)| {
            value["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"].as_str()
        })
        .collect();
    assert_eq!(arguments, "{\"a\":1}");
    assert!(has_loss(&losses, "/output/0/arguments", LossKind::Dropped));

    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, &responses_stream, &options());
    assert!(!output.contains("EXTRA"), "{output}");
    assert!(has_loss(&losses, "/output/0/arguments", LossKind::Dropped));
}

#[test]
fn stream_extension_fields_are_reported() {
    let chat_stream = format!(
        "{}{}",
        data_frame(&json!({
            "id": "x", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {"content": "hi"}, "finish_reason": "stop",
                "mystery": 42}]
        })),
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, RESPONSES, &chat_stream, &options());
    assert!(has_loss(&losses, "/choices/0/mystery", LossKind::Dropped));

    let anthropic_stream = format!(
        "{}{}{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 0}
            }})
        ),
        event_frame(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": "", "mystery": 1}})
        ),
        event_frame(
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "hi", "extra": 2}})
        ),
        event_frame(
            "message_delta",
            &json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 1}, "md_extra": 3})
        ),
        event_frame(
            "message_stop",
            &json!({"type": "message_stop", "stop_extra": 4})
        )
    );
    let (_, losses) = convert_stream(ANTHROPIC, RESPONSES, &anthropic_stream, &options());
    for path in [
        "/content_block/mystery",
        "/delta/extra",
        "/md_extra",
        "/stop_extra",
    ] {
        assert!(has_loss(&losses, path, LossKind::Dropped), "{path}");
    }

    let responses_stream = format!(
        "{}{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "mystery": 1
            }, "envelope": 2, "sequence_number": 0})
        ),
        event_frame(
            "response.output_item.added",
            &json!({"type": "response.output_item.added", "output_index": 0,
                "item": {"id": "msg_1", "type": "message", "role": "assistant",
                    "content": [], "item_extra": 3}, "sequence_number": 1})
        ),
        event_frame(
            "response.content_part.added",
            &json!({"type": "response.content_part.added", "item_id": "msg_1",
                "output_index": 0, "content_index": 0,
                "part": {"type": "output_text", "text": "", "annotations": [],
                    "logprobs": [], "part_extra": 4},
                "sequence_number": 2})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }, "sequence_number": 3})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, &responses_stream, &options());
    for path in [
        "/envelope",
        "/response/mystery",
        "/item/item_extra",
        "/part/part_extra",
    ] {
        assert!(has_loss(&losses, path, LossKind::Dropped), "{path}");
    }

    let null_unknown = format!(
        "{}{}",
        data_frame(&json!({
            "id": "x", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "nulltop": null,
            "choices": [{"index": 0, "delta": {"content": "hi"}, "finish_reason": "stop"}]
        })),
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, &null_unknown, &options());
    assert!(!has_loss(&losses, "/nulltop", LossKind::Dropped));
}

#[test]
fn annotations_data_urls_and_search_results_are_preserved() {
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &chat_completion(
            json!({
                "role": "assistant", "content": "see",
                "annotations": [{"type": "url_citation", "url_citation": {"url": "https://x"}}]
            }),
            "stop",
        ),
    );
    let annotation = &body["output"][0]["content"][0]["annotations"][0];
    assert_eq!(annotation["title"], "");
    assert_eq!(annotation["start_index"], 0);
    assert_eq!(annotation["end_index"], 0);
    for path in [
        "/choices/0/message/annotations/0/url_citation/title",
        "/choices/0/message/annotations/0/url_citation/start_index",
        "/choices/0/message/annotations/0/url_citation/end_index",
    ] {
        assert!(has_loss(&losses, path, LossKind::Synthesized), "{path}");
    }

    for url in [
        "DATA:image/png;BASE64,QUJD",
        "data:image/png;name=x;base64,QUJD",
    ] {
        let (body, _) = convert_input(
            OPENAI,
            ANTHROPIC,
            &json!({
                "model": "m",
                "messages": [{"role": "user", "content": [
                    {"type": "image_url", "image_url": {"url": url}}
                ]}]
            }),
        );
        assert_eq!(
            body["messages"][0]["content"][0]["source"]["type"],
            "base64"
        );
        assert_eq!(
            body["messages"][0]["content"][0]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(body["messages"][0]["content"][0]["source"]["data"], "QUJD");
    }

    let (body, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m", "max_tokens": 16,
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "q"},
                {"type": "search_result", "source": "web", "title": "t",
                 "content": [{"type": "text", "text": "passage"}]}
            ]}]
        }),
    );
    assert!(
        body["messages"][0]["content"]
            .as_array()
            .expect("content")
            .iter()
            .any(|part| part["type"] == "text" && part["text"] == "passage"),
        "{body}"
    );
    assert!(has_loss(
        &losses,
        "/messages/0/content/1",
        LossKind::Approximated
    ));
}

#[test]
fn empty_signature_deltas_are_not_losses() {
    let stream = format!(
        "{}{}{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 0}
            }})
        ),
        event_frame(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "thinking", "thinking": "", "signature": ""}})
        ),
        event_frame(
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "signature_delta", "signature": ""}})
        ),
        event_frame(
            "message_delta",
            &json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 1}})
        ),
        event_frame("message_stop", &json!({"type": "message_stop"}))
    );
    let (_, losses) = convert_stream(ANTHROPIC, OPENAI, &stream, &options());
    assert!(!has_loss(&losses, "/delta/signature", LossKind::Dropped));
}

#[test]
fn responses_obfuscation_is_preserved_only_where_representable() {
    let stream = format!(
        "{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "sequence_number": 0, "obfuscation": "abc",
            "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "sequence_number": 1, "obfuscation": "def",
            "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        )
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, &stream, &options());
    assert!(output.contains("\"obfuscation\":\"abc\""), "{output}");
    assert!(!has_loss(&losses, "/obfuscation", LossKind::Dropped));

    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, &stream, &options());
    assert_eq!(
        losses
            .iter()
            .filter(|loss| loss.path == "/obfuscation" && loss.kind == LossKind::Dropped)
            .count(),
        1
    );
}

#[test]
fn empty_trailing_assistant_after_block_encoding_is_dropped() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "reasoning_content": "think"}
            ]
        }),
    );
    assert_eq!(body["messages"].as_array().expect("messages").len(), 1);
    assert!(!body.to_string().contains("\"text\":\" \""));
    assert!(has_loss(&losses, "/messages/1", LossKind::Dropped));
}

#[test]
fn unknown_responses_content_parts_are_reported_in_streams() {
    let stream = format!(
        "{}{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "sequence_number": 0, "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.content_part.added",
            &json!({"type": "response.content_part.added", "sequence_number": 1,
                "item_id": "msg_1", "output_index": 0, "content_index": 0,
                "part": {"type": "future_part", "text": "important"}})
        ),
        event_frame(
            "response.output_item.done",
            &json!({"type": "response.output_item.done", "sequence_number": 2,
            "output_index": 0, "item": {
                "id": "msg_1", "type": "message", "role": "assistant",
                "content": [{"type": "future_part", "text": "important"}]
            }})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "sequence_number": 3, "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, &stream, &options());
    assert!(has_loss(&losses, "/part", LossKind::Dropped));
    assert!(has_loss(&losses, "/item/content/0", LossKind::Dropped));
}

#[test]
fn empty_trailing_text_block_reports_its_removal() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "a"},
                    {"type": "text", "text": ""}
                ]}
            ]
        }),
    );
    assert_eq!(
        body["messages"][1]["content"],
        json!([{"type": "text", "text": "a"}])
    );
    assert!(has_loss(
        &losses,
        "/messages/1/content/1",
        LossKind::Invalid
    ));
}

#[test]
fn search_result_cache_breakpoints_are_carried_to_the_target() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m", "max_tokens": 16,
            "messages": [{"role": "user", "content": [{
                "type": "search_result", "source": "web", "title": "t",
                "cache_control": {"type": "ephemeral", "ttl": "5m"},
                "content": [{"type": "text", "text": "passage",
                    "cache_control": {"type": "ephemeral", "ttl": "1h"}}]
            }]}]
        }),
    );
    let part = &body["messages"][0]["content"][0];
    assert_eq!(part["type"], "text");
    assert_eq!(part["text"], "passage");
    assert_eq!(part["prompt_cache_breakpoint"]["ttl"], "30m");
    assert!(has_loss(
        &losses,
        "/messages/0/content/0/content/0",
        LossKind::Dropped
    ));
}

#[test]
fn nested_stream_extension_fields_are_reported() {
    let chat_stream = format!(
        "{}{}",
        data_frame(&json!({
            "id": "x", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {"function_call": {
                "name": "f", "arguments": "{}", "zz_probe": 1
            }}, "finish_reason": "function_call"}]
        })),
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, RESPONSES, &chat_stream, &options());
    assert!(has_loss(
        &losses,
        "/choices/0/delta/function_call/zz_probe",
        LossKind::Dropped
    ));

    let anthropic_stream = format!(
        "{}{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 0}
            }})
        ),
        event_frame(
            "message_delta",
            &json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 1,
                    "output_tokens_details": {"thinking_tokens": 0, "zz_probe": 1},
                    "server_tool_use": {"web_search_requests": 0,
                        "web_fetch_requests": 0, "zz_probe": 2}}})
        ),
        event_frame("message_stop", &json!({"type": "message_stop"})),
        ""
    );
    let (_, losses) = convert_stream(ANTHROPIC, OPENAI, &anthropic_stream, &options());
    assert!(has_loss(
        &losses,
        "/usage/output_tokens_details/zz_probe",
        LossKind::Dropped
    ));
    assert!(has_loss(
        &losses,
        "/usage/server_tool_use/zz_probe",
        LossKind::Dropped
    ));

    let responses_stream = format!(
        "{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "sequence_number": 0, "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "in_progress", "output": [],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.reasoning_summary_part.added",
            &json!({"type": "response.reasoning_summary_part.added", "sequence_number": 1,
                "item_id": "rs_1", "output_index": 0, "summary_index": 0,
                "part": {"type": "summary_text", "text": "sum", "zz_probe": 3}})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "sequence_number": 2, "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed",
                "output": [{"id": "rs_1", "type": "reasoning",
                    "summary": [{"type": "summary_text", "text": "sum", "zz_probe": 2}],
                    "content": [{"type": "reasoning_text", "text": "think", "zz_probe": 1}]}],
                "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, &responses_stream, &options());
    for path in [
        "/part/zz_probe",
        "/item/content/0/zz_probe",
        "/item/summary/0/zz_probe",
    ] {
        assert!(has_loss(&losses, path, LossKind::Dropped), "{path}");
    }
}

#[test]
fn error_type_losses_point_at_the_source_field() {
    let failed = json!({
        "id": "r", "object": "response", "created_at": 1, "model": "m",
        "status": "failed", "output": [],
        "error": {"code": "server_error", "message": "boom"},
        "usage": null
    });
    let (_, losses) = convert_output(RESPONSES, ANTHROPIC, &failed);
    assert!(has_loss(&losses, "/error/code", LossKind::Approximated));
    assert!(!has_loss(&losses, "/error/type", LossKind::Approximated));

    let flat = json!({"code": "x", "message": "boom"});
    let (_, losses) = convert_output(OPENAI, ANTHROPIC, &flat);
    assert!(has_loss(&losses, "/code", LossKind::Approximated));
    assert!(!has_loss(&losses, "/error/type", LossKind::Approximated));
}

#[test]
fn failed_response_stream_error_paths_are_event_relative() {
    let failed = format!(
        "{}",
        event_frame(
            "response.failed",
            &json!({"type": "response.failed", "sequence_number": 1, "response": {
                "id": "r", "object": "response", "created_at": 1, "status": "failed",
                "model": "g", "output": [],
                "error": {"type": "server_error", "message": "boom", "param": "p",
                    "code": "server_error"},
                "incomplete_details": null, "usage": null
            }})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, &failed, &options());
    for path in [
        "/response/error/code",
        "/response/error/param",
        "/response/error/type",
    ] {
        assert!(
            has_loss(&losses, path, LossKind::Dropped)
                || has_loss(&losses, path, LossKind::Approximated),
            "{path}"
        );
    }
    assert!(!has_loss(&losses, "/error/code", LossKind::Dropped));

    let code_only = event_frame(
        "response.failed",
        &json!({"type": "response.failed", "sequence_number": 1, "response": {
            "id": "r", "object": "response", "created_at": 1, "status": "failed",
            "model": "g", "output": [],
            "error": {"code": "server_error", "message": "boom"},
            "incomplete_details": null, "usage": null
        }}),
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, &code_only, &options());
    assert!(has_loss(
        &losses,
        "/response/error/code",
        LossKind::Approximated
    ));
    assert!(!has_loss(&losses, "/error/code", LossKind::Approximated));
}

#[test]
fn flat_error_field_paths_match_the_source_shape() {
    let flat = json!({"code": "server_error", "message": "boom", "request_id": "r1"});
    let (_, losses) = convert_output(OPENAI, ANTHROPIC, &flat);
    assert!(has_loss(&losses, "/code", LossKind::Dropped));
    assert!(!has_loss(&losses, "/error/code", LossKind::Dropped));

    let event = format!(
        "{}",
        event_frame(
            "error",
            &json!({"type": "error", "sequence_number": 1, "code": "server_error",
                "message": "boom", "param": "p"})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, &event, &options());
    assert!(has_loss(&losses, "/code", LossKind::Dropped));
    assert!(has_loss(&losses, "/param", LossKind::Dropped));
    assert!(!has_loss(&losses, "/error/code", LossKind::Dropped));
}

#[test]
fn inner_search_result_cache_control_keeps_its_source_path() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m", "max_tokens": 16,
            "messages": [{"role": "user", "content": [{
                "type": "search_result", "source": "web", "title": "t",
                "content": [{"type": "text", "text": "passage",
                    "cache_control": {"type": "ephemeral"}}]
            }]}]
        }),
    );
    assert!(has_loss(
        &losses,
        "/messages/0/content/0/content/0/cache_control",
        LossKind::Approximated
    ));
}

#[test]
fn empty_responses_error_type_falls_back_to_code() {
    let error = json!({
        "error": {"type": "", "code": "server_error", "message": "boom"}
    });
    let (body, losses) = convert_output(RESPONSES, OPENAI, &error);
    assert_eq!(body["error"]["type"], "server_error");
    assert!(has_loss(&losses, "/error/type", LossKind::Invalid));
    assert!(has_loss(&losses, "/error/code", LossKind::Approximated));

    let (body, losses) = convert_output(RESPONSES, ANTHROPIC, &error);
    assert_eq!(body["error"]["type"], "api_error");
    assert!(has_loss(&losses, "/error/type", LossKind::Invalid));
    assert!(has_loss(&losses, "/error/code", LossKind::Approximated));
    assert!(has_loss(&losses, "/error/code", LossKind::Dropped));

    let no_code = json!({"error": {"type": "", "message": "boom"}});
    let (body, losses) = convert_output(RESPONSES, OPENAI, &no_code);
    assert_eq!(body["error"]["type"], "api_error");
    assert!(has_loss(&losses, "/error/type", LossKind::Invalid));
    assert!(has_loss(&losses, "/error/type", LossKind::Synthesized));
}

#[test]
fn float_timestamps_and_bom_json_are_accepted() {
    let (body, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r", "object": "response", "created_at": 100.5,
            "model": "m", "status": "completed", "output": [],
            "parallel_tool_calls": true, "tool_choice": "auto", "tools": [],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
        }),
    );
    assert_eq!(body["created"], 100);
    assert!(has_loss(&losses, "/created_at", LossKind::Approximated));

    let chat = chat_completion(json!({"role": "assistant", "content": "hi"}), "stop");
    let mut bom = String::from('\u{feff}');
    bom.push_str(&chat.to_string());
    let output = convert_output_output(OPENAI, ANTHROPIC, &bom);
    assert!(output.body.contains("\"text\":\"hi\""), "{}", output.body);
}

#[test]
fn anthropic_requests_start_with_user_and_keep_forced_tool_choice() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m", "max_tokens": 16,
            "messages": [{"role": "assistant", "content": "hi"}]
        }),
    );
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert!(has_loss(&losses, "/messages", LossKind::Synthesized));

    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m", "max_tokens": 16,
            "messages": [{"role": "user", "content": "q"}],
            "tools": [
                {"type": "function", "function": {"name": "a", "parameters": {"type": "object"}}},
                {"type": "function", "function": {"name": "b", "parameters": {"type": "object"}}}
            ],
            "tool_choice": {"type": "allowed_tools",
                "allowed_tools": {"mode": "required", "tools": [
                    {"type": "function", "function": {"name": "a"}}
                ]}}
        }),
    );
    assert_eq!(body["tool_choice"], json!({"type": "any"}));
    assert!(has_loss(&losses, "/tool_choice", LossKind::Approximated));
}

#[test]
fn chat_to_responses_stream_orders_reasoning_before_message() {
    let stream = format!(
        "{}{}{}",
        data_frame(&json!({
            "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": null,
                "delta": {"role": "assistant", "reasoning_content": "think", "content": "hi"}}]
        })),
        data_frame(&json!({
            "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": "stop", "delta": {}}]
        })),
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, &stream, &options());
    let reasoning = output
        .find("\"type\":\"reasoning\"")
        .expect("reasoning item");
    let message = output.find("\"type\":\"message\"").expect("message item");
    assert!(reasoning < message, "{output}");
}

#[test]
fn orphan_tool_results_and_malformed_optional_fields_are_reported() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m", "max_tokens": 10,
            "messages": [{"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "missing", "content": "x"}
            ]}]
        }),
    );
    assert!(has_loss(&losses, "/messages/0", LossKind::Dropped));

    let (_, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r", "object": "response", "created_at": 1, "model": "m",
            "status": "completed",
            "output": [{"type": "message", "id": "msg_1", "role": "assistant",
                "status": "completed", "content": [
                    {"type": "output_text", "text": "hi", "annotations": {}, "logprobs": []}
                ]}],
            "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
        }),
    );
    assert!(has_loss(
        &losses,
        "/output/0/content/0/annotations",
        LossKind::Invalid
    ));

    let (_, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": "stop",
                "message": {"role": "assistant", "content": "hi"},
                "logprobs": "bad"}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert!(has_loss(&losses, "/choices/0/logprobs", LossKind::Invalid));
}

#[test]
fn responses_item_ids_and_required_defaults_are_loss_reported() {
    let (_, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r", "object": "response", "created_at": 1, "model": "m",
            "status": "completed",
            "output": [{"type": "message", "id": "msg_a", "role": "assistant",
                "status": "completed", "content": [
                    {"type": "output_text", "text": "hi", "annotations": [], "logprobs": []}
                ]}],
            "parallel_tool_calls": true, "tool_choice": "auto", "tools": []
        }),
    );
    assert!(has_loss(&losses, "/output/0/id", LossKind::Dropped));

    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &chat_completion(json!({"role": "assistant", "content": "hi"}), "stop"),
    );
    assert!(body["temperature"].is_null());
    assert!(body["top_p"].is_null());
    assert_eq!(body["metadata"], json!({}));
    assert!(body.get("truncation").is_none());
    for path in [
        "/output/0/id",
        "/parallel_tool_calls",
        "/tool_choice",
        "/tools",
    ] {
        assert!(
            has_loss(&losses, path, LossKind::Synthesized),
            "{path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn synthesized_input_item_ids_point_at_the_target_index() {
    let (_, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "u1"},
                {"role": "user", "content": "u2"},
                {"role": "assistant", "content": "a", "reasoning_content": "think"}
            ]
        }),
    );
    assert!(has_loss(&losses, "/input/2/id", LossKind::Synthesized));
    assert!(!has_loss(&losses, "/input/0/id", LossKind::Synthesized));
}

#[test]
fn duplicate_response_tool_ids_and_speed_mapping_are_reported() {
    let (body, losses) = convert_output(
        OPENAI,
        ANTHROPIC,
        &json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {
                "role": "assistant", "content": null, "tool_calls": [
                    {"id": "dup", "type": "function", "function": {"name": "f", "arguments": "{}"}},
                    {"id": "dup", "type": "function", "function": {"name": "g", "arguments": "{}"}}
                ]
            }}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert_eq!(body["content"].as_array().expect("content").len(), 1);
    assert!(has_loss(
        &losses,
        "/choices/0/message/tool_calls/1",
        LossKind::Dropped
    ));

    let mut message = anthropic_message(json!([text_block("hi")]), "end_turn");
    message["usage"] = json!({"input_tokens": 1, "output_tokens": 1, "speed": "fast"});
    let (_, losses) = convert_output(ANTHROPIC, OPENAI, &message);
    assert!(has_loss(&losses, "/usage/speed", LossKind::Approximated));
}

#[test]
fn truncated_responses_tool_stream_reports_the_dropped_call() {
    let stream = format!(
        "{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "sequence_number": 0, "response": {
                "id": "r", "object": "response", "created_at": 1, "status": "in_progress",
                "model": "m", "output": [], "usage": null
            }})
        ),
        event_frame(
            "response.output_item.added",
            &json!({"type": "response.output_item.added", "sequence_number": 1,
                "output_index": 0, "item": {"id": "fc_0", "type": "function_call",
                    "call_id": "c1", "name": "f", "arguments": "", "status": "in_progress"}})
        ),
        event_frame(
            "response.function_call_arguments.delta",
            &json!({"type": "response.function_call_arguments.delta", "sequence_number": 2,
                "output_index": 0, "item_id": "fc_0", "delta": "{\"a\":"})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, &stream, &options());
    assert!(has_loss(&losses, "/output/0", LossKind::Dropped));
}

#[test]
fn responses_item_ids_are_reported_for_input_and_streams() {
    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m", "max_output_tokens": 16,
            "input": [
                {"role": "user", "content": "hi"},
                {"type": "reasoning", "id": "rs_z", "status": "completed",
                 "summary": [{"type": "summary_text", "text": "t"}],
                 "encrypted_content": "e"},
                {"type": "function_call", "id": "fc_z", "call_id": "c1",
                 "name": "f", "arguments": "{}", "status": "completed"}
            ]
        }),
    );
    assert!(has_loss(&losses, "/input/1/id", LossKind::Dropped));
    assert!(has_loss(&losses, "/input/2/id", LossKind::Dropped));

    let stream = format!(
        "{}{}{}{}",
        event_frame(
            "response.created",
            &json!({"type": "response.created", "sequence_number": 0, "response": {
                "id": "r", "object": "response", "created_at": 1, "status": "in_progress",
                "model": "m", "output": [], "parallel_tool_calls": true,
                "tool_choice": "auto", "tools": []
            }})
        ),
        event_frame(
            "response.output_item.added",
            &json!({"type": "response.output_item.added", "sequence_number": 1,
                "output_index": 0, "item": {"id": "fc_a", "type": "function_call",
                    "call_id": "c1", "name": "f", "arguments": ""}})
        ),
        event_frame(
            "response.output_item.done",
            &json!({"type": "response.output_item.done", "sequence_number": 2,
                "output_index": 0, "item": {"id": "fc_a", "type": "function_call",
                    "call_id": "c1", "name": "f", "arguments": "{}"}})
        ),
        event_frame(
            "response.completed",
            &json!({"type": "response.completed", "sequence_number": 3, "response": {
                "id": "r", "object": "response", "created_at": 1, "model": "m",
                "status": "completed", "output": [], "parallel_tool_calls": true,
                "tool_choice": "auto", "tools": [],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }})
        )
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, &stream, &options());
    assert!(has_loss(&losses, "/output/0/id", LossKind::Dropped));
}
