//! Offline regression tests derived from previously failing reproducers.

mod support;

use nazgul::{ConversionOptions, LossKind, ThinkingField};
use serde_json::{Map, Value, json};
use support::*;

// ---------------------------------------------------------------------------
// Responses input item grouping (request direction)
// ---------------------------------------------------------------------------

#[test]
fn responses_reasoning_and_function_call_form_one_assistant_turn() {
    let (body, _) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "go"},
                {"type": "reasoning", "id": "rs_1", "summary": [],
                 "content": [{"type": "reasoning_text", "text": "think"}]},
                {"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "ok"}
            ]
        }),
    );
    let messages = body["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3, "{body}");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["reasoning_content"], "think");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[2]["role"], "tool");
}

#[test]
fn responses_assistant_message_and_tool_call_form_one_assistant_turn() {
    let (body, _) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "go"},
                {"type": "message", "role": "assistant",
                 "content": [{"type": "output_text", "text": "calling", "annotations": []}]},
                {"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "ok"}
            ]
        }),
    );
    let messages = body["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3, "{body}");
    assert_eq!(messages[1]["content"], "calling");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_1");
}

// ---------------------------------------------------------------------------
// Anthropic prefill semantics
// ---------------------------------------------------------------------------

#[test]
fn anthropic_prefill_is_reported_for_both_openai_targets() {
    let request = json!({
        "model": "m",
        "max_tokens": 10,
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": "The answer is"}
        ]
    });
    for target in [OPENAI, RESPONSES] {
        let (_, losses) = convert_input(ANTHROPIC, target, &request);
        assert!(
            losses
                .iter()
                .any(|loss| loss.path == "/messages/1" && loss.kind == LossKind::Approximated),
            "{target}: {:#?}",
            losses
        );
    }
}

// ---------------------------------------------------------------------------
// Prompt caching
// ---------------------------------------------------------------------------

#[test]
fn chat_explicit_cache_uses_request_ttl_without_automatic_breakpoint() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "cached",
                 "prompt_cache_breakpoint": {"mode": "explicit"}}
            ]}],
            "prompt_cache_options": {"mode": "explicit", "ttl": "30m"}
        }),
    );
    assert!(body.get("cache_control").is_none(), "{body}");
    assert_eq!(
        body["messages"][0]["content"][0]["cache_control"]["ttl"],
        "1h"
    );
    expect_losses(
        &losses,
        &[(
            "/messages/0/content/0/prompt_cache_breakpoint",
            LossKind::Approximated,
        )],
    );
}

// ---------------------------------------------------------------------------
// Documents and files
// ---------------------------------------------------------------------------

#[test]
fn chat_rejects_non_pdf_file_parts_and_uses_text_for_text_documents() {
    // A text document becomes a text content part.
    let (body, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m", "max_tokens": 10,
            "messages": [{"role": "user", "content": [
                {"type": "document", "title": "notes.txt",
                 "source": {"type": "text", "media_type": "text/plain", "data": "hello"}}
            ]}]
        }),
    );
    assert_eq!(body["messages"][0]["content"], "hello", "{body}");
    assert!(body["messages"][0]["content"].get(0).is_none());
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated),
        "{losses:#?}"
    );

    // A non-PDF URL document is not a valid Anthropic URL document source.
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [{"role": "user", "content": [
                {"type": "input_file", "filename": "report.docx",
                 "file_url": "https://example.com/report.docx"}
            ]}]
        }),
    );
    expect_losses(
        &losses,
        &[("/input/0/content/0/file_url", LossKind::Dropped)],
    );
}

#[test]
fn responses_json_files_are_converted_as_text_documents() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [{"role": "user", "content": [
                {"type": "input_file", "filename": "config.json",
                 "file_data": "data:application/json;base64,eyJhIjoxfQ=="}
            ]}]
        }),
    );
    assert_eq!(
        body["messages"][0]["content"][0]["type"], "document",
        "{body}"
    );
    assert_eq!(body["messages"][0]["content"][0]["source"]["type"], "text");
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["data"],
        "{\"a\":1}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated),
        "{losses:#?}"
    );
}

// ---------------------------------------------------------------------------
// Tool pairing
// ---------------------------------------------------------------------------

#[test]
fn orphan_chat_tool_result_is_dropped() {
    let (body, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "previous_response_id": "resp_1",
            "input": [{"type": "function_call_output", "call_id": "call_1", "output": "42"}]
        }),
    );
    assert!(
        !body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .any(|message| message["role"] == "tool"),
        "{body}"
    );
    expect_losses(&losses, &[("/input/0", LossKind::Dropped)]);
}

// ---------------------------------------------------------------------------
// URL citation annotations
// ---------------------------------------------------------------------------

#[test]
fn url_citations_round_trip_between_chat_and_responses() {
    let chat = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {
            "role": "assistant", "content": "See source.",
            "annotations": [{"type": "url_citation", "url_citation": {
                "url": "https://example.com", "title": "Example",
                "start_index": 0, "end_index": 3
            }}]
        }, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    let (responses, _) = convert_output(OPENAI, RESPONSES, &chat);
    assert_eq!(
        responses["output"][0]["content"][0]["annotations"],
        json!([{
            "type": "url_citation", "url": "https://example.com",
            "title": "Example", "start_index": 0, "end_index": 3
        }])
    );
    let (back, _) = convert_output(RESPONSES, OPENAI, &responses);
    assert_eq!(
        back["choices"][0]["message"]["annotations"],
        json!([{"type": "url_citation", "url_citation": {
            "url": "https://example.com", "title": "Example",
            "start_index": 0, "end_index": 3
        }}])
    );
}

// ---------------------------------------------------------------------------
// Logprobs request intent
// ---------------------------------------------------------------------------

#[test]
fn chat_logprobs_request_adds_responses_include() {
    let (body, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "logprobs": true,
            "top_logprobs": 3
        }),
    );
    assert_eq!(body["top_logprobs"], 3);
    assert!(
        body["include"]
            .as_array()
            .expect("include")
            .contains(&json!("message.output_text.logprobs")),
        "{body}"
    );
    assert!(losses.is_empty(), "{losses:#?}");
}

#[test]
fn responses_include_logprobs_is_realized_by_chat_logprobs() {
    let strict = ConversionOptions {
        strict: true,
        ..ConversionOptions::default()
    };
    let output = nazgul::convert_with_options(
        nazgul::Direction::Input,
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "include": ["message.output_text.logprobs"],
            "top_logprobs": 3
        })
        .to_string(),
        &strict,
    )
    .expect("the include entry is realized by Chat logprobs");
    let body: serde_json::Value = serde_json::from_str(&output.body).unwrap();
    assert_eq!(body["logprobs"], true);
    assert_eq!(body["top_logprobs"], 3);
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[test]
fn failed_responses_object_reports_discarded_fields() {
    let (_, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "resp_1", "object": "response", "created_at": 1,
            "status": "failed", "model": "m",
            "output": [{"type": "message", "id": "msg_1", "role": "assistant",
                        "content": [{"type": "output_text", "text": "partial"}]}],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2},
            "error": {"type": "server_error", "message": "boom"}
        }),
    );
    for path in ["/output", "/status", "/usage"] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "missing drop at {path}: {losses:#?}"
        );
    }
}

#[test]
fn openai_error_type_is_preserved_between_openai_protocols() {
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({"error": {"type": "insufficient_quota", "message": "quota", "code": "insufficient_quota"}}),
    );
    assert_eq!(body["error"]["type"], "insufficient_quota");
    assert_eq!(body["error"]["code"], "insufficient_quota");
    assert!(
        !losses.iter().any(|loss| loss.path == "/error/type"),
        "{losses:#?}"
    );
}

// ---------------------------------------------------------------------------
// Streaming snapshots
// ---------------------------------------------------------------------------

#[test]
fn responses_terminal_snapshot_replays_missing_output() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[",
        "{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"FINAL\",\"annotations\":[],\"logprobs\":[]}]},",
        "{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{}\",\"status\":\"completed\"}",
        "],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(output.contains("FINAL"), "{output}");
    assert!(output.contains("call_1"), "{output}");
    assert!(
        output.contains("\"finish_reason\":\"tool_calls\""),
        "{output}"
    );
}

#[test]
fn responses_multipart_terminal_content_is_preserved_once() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[",
        "{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[",
        "{\"type\":\"output_text\",\"text\":\"A\",\"annotations\":[],\"logprobs\":[]},",
        "{\"type\":\"output_text\",\"text\":\"B\",\"annotations\":[],\"logprobs\":[]}]}",
        "],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(output.contains('A') && output.contains('B'), "{output}");
    let text: String = output
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| data.contains("completion.chunk"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
        .filter_map(|chunk| {
            chunk["choices"][0]["delta"]["content"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(text, "AB");
    expect_losses(&losses, &[("/content", LossKind::Approximated)]);
}

#[test]
fn chat_custom_tool_delta_keeps_input_without_repeated_type() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"custom\",\"custom\":{\"name\":\"c\",\"input\":\"abc\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"custom\":{\"input\":\"def\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let completed = output
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| data.contains("response.completed"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
        .last()
        .expect("terminal response");
    assert_eq!(
        completed["response"]["output"][0]["input"], "abcdef",
        "{output}"
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.description.contains("dropped")),
        "{losses:#?}"
    );
}

// ---------------------------------------------------------------------------
// Loss contracts
// ---------------------------------------------------------------------------

#[test]
fn reserved_custom_thinking_field_reports_no_spurious_loss() {
    let options = ConversionOptions {
        thinking: ThinkingField::Custom("content".into()),
        ..ConversionOptions::default()
    };
    let output = nazgul::convert_with_options(
        nazgul::Direction::Input,
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "assistant", "content": "hello"}]
        })
        .to_string(),
        &options,
    )
    .expect("conversion succeeds");
    assert!(
        !output
            .losses
            .iter()
            .any(|loss| loss.path == "/messages/0/content"),
        "{:#?}",
        output.losses
    );
    assert!(output.body.contains("hello"));
}

#[test]
fn empty_refusal_is_not_emitted_as_an_empty_anthropic_text_block() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "refusal": ""}
            ]
        }),
    );
    // The empty refusal is invalid and the trailing assistant turn has no
    // representable content, so the whole message is dropped.
    assert_eq!(body["messages"].as_array().expect("messages").len(), 1);
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Invalid),
        "{losses:#?}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/messages/1"),
        "{losses:#?}"
    );
}

#[test]
fn default_max_tokens_zero_is_clamped() {
    let options = ConversionOptions {
        default_max_tokens: 0,
        ..ConversionOptions::default()
    };
    let output = nazgul::convert_with_options(
        nazgul::Direction::Input,
        OPENAI,
        ANTHROPIC,
        &json!({"model": "m", "messages": [{"role": "user", "content": "q"}]}).to_string(),
        &options,
    )
    .expect("conversion succeeds");
    let body: serde_json::Value = serde_json::from_str(&output.body).unwrap();
    assert_eq!(body["max_tokens"], 1);
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.path == "/max_tokens" && loss.kind == LossKind::Approximated),
        "{:#?}",
        output.losses
    );
}

#[test]
fn responses_response_reasoning_config_is_reported() {
    let (_, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r", "object": "response", "created_at": 1, "status": "completed",
            "model": "m", "reasoning": {"effort": "high"},
            "output": [{"type": "message", "id": "msg_1", "role": "assistant",
                        "content": [{"type": "output_text", "text": "hi"}]}],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
        }),
    );
    expect_losses(&losses, &[("/reasoning", LossKind::Dropped)]);
}

#[test]
fn redacted_thinking_reports_the_block_type_loss() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m", "max_tokens": 10,
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [
                    {"type": "redacted_thinking", "data": "OPAQUE"}
                ]}
            ]
        }),
    );
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Approximated
            && loss.description.contains("redacted_thinking")),
        "{losses:#?}"
    );
}

// ---------------------------------------------------------------------------
// Initial regression coverage
// ---------------------------------------------------------------------------

fn stream_data(output: &str) -> Vec<serde_json::Value> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .filter_map(|data| serde_json::from_str(data).ok())
        .collect()
}

fn chat_tool_arguments(output: &str) -> String {
    let mut arguments = String::new();
    for chunk in stream_data(output) {
        if let Some(calls) = chunk["choices"][0]["delta"]["tool_calls"].as_array() {
            for call in calls {
                if let Some(value) = call["function"]["arguments"].as_str() {
                    arguments.push_str(value);
                }
            }
        }
    }
    arguments
}

#[test]
fn responses_file_data_is_a_data_url() {
    let (body, _) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m", "max_tokens": 10,
            "messages": [{"role": "user", "content": [
                {"type": "document", "title": "notes.txt",
                 "source": {"type": "text", "media_type": "text/plain", "data": "hello"}}
            ]}]
        }),
    );
    assert_eq!(
        body["input"][0]["content"][0]["file_data"],
        "data:text/plain;base64,aGVsbG8="
    );

    let (body, _) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m", "max_tokens": 10,
            "messages": [{"role": "user", "content": [
                {"type": "document", "title": "a.pdf",
                 "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0="}}
            ]}]
        }),
    );
    assert_eq!(
        body["input"][0]["content"][0]["file_data"],
        "data:application/pdf;base64,JVBERi0="
    );
}

#[test]
fn anthropic_cache_breakpoint_limit_is_enforced() {
    let content: Vec<serde_json::Value> = (0..4)
        .map(|index| {
            json!({
                "type": "text",
                "text": index.to_string(),
                "prompt_cache_breakpoint": {"mode": "explicit"}
            })
        })
        .collect();
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": content}],
            "prompt_cache_retention": "24h"
        }),
    );
    let breakpoints = body["messages"][0]["content"]
        .as_array()
        .expect("content")
        .iter()
        .filter(|part| part.get("cache_control").is_some())
        .count();
    assert_eq!(breakpoints, 4, "{body}");
    assert!(body.get("cache_control").is_none(), "{body}");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/prompt_cache_retention"),
        "{losses:#?}"
    );
}

#[test]
fn failed_stream_response_reports_discarded_fields() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"failed\",",
        "\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"PARTIAL\"}]}],",
        "\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2},",
        "\"error\":{\"code\":\"server_error\",\"message\":\"boom\"}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    for path in ["/response/output", "/response/status", "/response/usage"] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "missing {path}: {losses:#?}"
        );
    }
}

#[test]
fn responses_terminal_tool_arguments_extend_the_streamed_prefix() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"\",\"status\":\"in_progress\"}}\n\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"{\\\"a\\\":\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"a\\\":1}\",\"status\":\"completed\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert_eq!(chat_tool_arguments(&output), "{\"a\":1}", "{output}");
}

#[test]
fn responses_snapshot_metadata_is_reported() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[",
        "{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"sum\"}]},",
        "{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\",",
        "\"annotations\":[{\"type\":\"url_citation\",\"url\":\"https://e.test\",\"title\":\"t\",\"start_index\":0,\"end_index\":2}],\"logprobs\":[]}]}",
        "],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/item/content/0/annotations"),
        "{losses:#?}"
    );
    assert!(
        losses.iter().any(|loss| loss.path == "/output/0/summary"),
        "{losses:#?}"
    );
}

#[test]
fn anthropic_target_preserves_multipart_structure_and_order() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"AAA\"}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":1,\"delta\":\"BBB\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"AAA\"},{\"type\":\"output_text\",\"text\":\"BBB\"}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    let frames = stream_data(&output);
    let text_blocks = frames
        .iter()
        .filter(|frame| {
            frame["type"] == "content_block_start" && frame["content_block"]["type"] == "text"
        })
        .count();
    assert!(text_blocks >= 2, "{output}");

    let ordered = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_2\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_2\",\"role\":\"assistant\",\"content\":[",
        "{\"type\":\"refusal\",\"refusal\":\"REFUSE\"},{\"type\":\"output_text\",\"text\":\"TEXT\"}]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, ANTHROPIC, ordered, &options());
    let sequence: Vec<String> = stream_data(&output)
        .iter()
        .filter(|frame| {
            frame["type"] == "content_block_delta" && frame["delta"]["type"] == "text_delta"
        })
        .filter_map(|frame| frame["delta"]["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(sequence, vec!["REFUSE", "TEXT"], "{output}");
}

#[test]
fn responses_stream_logprobs_are_preserved_for_chat() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Hi\",",
        "\"logprobs\":[{\"token\":\"Hi\",\"logprob\":-0.1,\"bytes\":[72,105],\"top_logprobs\":[]}]}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\",\"annotations\":[],\"logprobs\":[{\"token\":\"Hi\",\"logprob\":-0.1,\"bytes\":[72,105],\"top_logprobs\":[]}]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(
        output.contains("\"logprobs\":{\"content\":[{\"bytes\":[72,105]"),
        "{output}"
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/logprobs"),
        "{losses:#?}"
    );
}

#[test]
fn chat_stream_non_content_logprobs_are_reported() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"The\"},",
        "\"logprobs\":{\"content\":[],\"refusal\":[],\"reasoning_content\":[{\"token\":\"The\",\"logprob\":-0.1,\"bytes\":[84,104,101],\"top_logprobs\":[]}]},",
        "\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/choices/0/logprobs/reasoning_content"),
        "{losses:#?}"
    );
}

#[test]
fn chat_stream_invalid_tool_arguments_are_preserved_for_responses() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"[1,2]\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    assert!(
        !losses.iter().any(|loss| loss.path.contains("arguments")),
        "{losses:#?}"
    );
    assert!(
        output.contains("\"arguments\":\"[1,2]\""),
        "both OpenAI protocols carry arguments as a raw string: {output}"
    );
}

#[test]
fn chat_stream_legacy_function_call_becomes_anthropic_tool_use() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"function_call\":{\"name\":\"lookup\",\"arguments\":\"{}\"}},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"function_call\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, ANTHROPIC, stream, &options());
    assert!(output.contains("\"type\":\"tool_use\""), "{output}");
    assert!(output.contains("\"name\":\"lookup\""), "{output}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.description.contains("not supported")),
        "{losses:#?}"
    );
}

#[test]
fn error_dialect_fallback_handles_target_valid_envelopes() {
    let strict = ConversionOptions::default();
    let output = nazgul::convert_with_options(
        nazgul::Direction::Input,
        OPENAI,
        RESPONSES,
        &json!({"error": {"code": "server_error", "message": "boom"}}).to_string(),
        &strict,
    )
    .expect("a Responses error without type is valid target output");
    let body: serde_json::Value = serde_json::from_str(&output.body).unwrap();
    assert!(body.get("error").is_some());

    let output = nazgul::convert_with_options(
        nazgul::Direction::Input,
        OPENAI,
        ANTHROPIC,
        &json!({
            "type": "error",
            "error": {"type": "overloaded_error", "message": "busy"},
            "request_id": "req_a"
        })
        .to_string(),
        &strict,
    )
    .expect("an Anthropic envelope is valid target output");
    let body: serde_json::Value = serde_json::from_str(&output.body).unwrap();
    assert_eq!(body["request_id"], "req_a");
    assert_eq!(body["error"]["type"], "overloaded_error");
}

#[test]
fn moderation_shapes_are_transformed_between_openai_protocols() {
    let result = json!({
        "type": "moderation_result", "model": "omni", "flagged": false,
        "categories": {}, "category_scores": {}, "category_applied_input_types": {}
    });
    let chat = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "Hi"}, "finish_reason": "stop"}],
        "moderation": {
            "input": {"type": "moderation_results", "model": "omni", "results": [result.clone()]},
            "output": {"type": "moderation_results", "model": "omni", "results": [result]}
        },
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    let (responses, _) = convert_output(OPENAI, RESPONSES, &chat);
    assert_eq!(
        responses["moderation"]["input"]["type"], "moderation_result",
        "{responses}"
    );
    let (back, _) = convert_output(RESPONSES, OPENAI, &responses);
    assert_eq!(
        back["moderation"]["input"]["type"], "moderation_results",
        "{back}"
    );
}

#[test]
fn responses_text_code_files_are_converted_and_binary_file_ids_dropped() {
    let (body, _) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [{"role": "user", "content": [
                {"type": "input_file", "filename": "main.py", "file_data": "cHJpbnQoMSk="}
            ]}]
        }),
    );
    assert_eq!(
        body["messages"][0]["content"][0]["source"]["data"], "print(1)",
        "{body}"
    );

    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [{"role": "user", "content": [
                {"type": "input_file", "filename": "report.docx", "file_id": "file-docx"}
            ]}]
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/input/0/content/0"),
        "{losses:#?}"
    );
}

#[test]
fn chat_trailing_assistant_to_anthropic_reports_prefill() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": "The answer is"}
            ]
        }),
    );
    expect_losses(&losses, &[("/messages/1", LossKind::Approximated)]);
}

#[test]
fn missing_item_id_in_done_does_not_duplicate_streamed_text() {
    let stream = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"DUP\"}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"DUP\"}]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert_eq!(output.matches("DUP").count(), 1, "{output}");
}

#[test]
fn chat_to_responses_defers_item_done_until_final_status() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let frames = stream_data(&output);
    let done_item = frames
        .iter()
        .find(|frame| frame["type"] == "response.output_item.done")
        .expect("item done");
    assert_eq!(done_item["item"]["status"], "incomplete", "{output}");
    let completed = frames
        .iter()
        .find(|frame| frame["type"] == "response.incomplete")
        .expect("terminal incomplete response");
    assert_eq!(completed["response"]["status"], "incomplete");
}

// ---------------------------------------------------------------------------
// Loss-path provenance
// ---------------------------------------------------------------------------

#[test]
fn low_token_limits_report_the_source_field_path() {
    // Anthropic `max_tokens` is not named `max_output_tokens` in the source.
    let (_, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 8,
            "messages": [{"role": "user", "content": "hi"}]
        }),
    );
    expect_losses(&losses, &[("/max_tokens", LossKind::Approximated)]);

    // Chat Completions may use either the current or the deprecated field.
    for field in ["max_completion_tokens", "max_tokens"] {
        let (_, losses) = convert_input(
            OPENAI,
            RESPONSES,
            &json!({
                "model": "m",
                "messages": [{"role": "user", "content": "hi"}],
                field: 8
            }),
        );
        expect_losses(
            &losses,
            &[(format!("/{field}").as_str(), LossKind::Approximated)],
        );
    }
}

#[test]
fn chat_logprob_null_bytes_point_at_the_choice_logprobs() {
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hi"},
                "finish_reason": "stop",
                "logprobs": {
                    "content": [{
                        "token": "Hi",
                        "logprob": -0.1,
                        "bytes": null,
                        "top_logprobs": [{"token": "Hi", "logprob": -0.1, "bytes": null}]
                    }],
                    "refusal": null
                }
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}
        }),
    );
    assert_eq!(
        body["output"][0]["content"][0]["logprobs"][0]["bytes"],
        json!([])
    );
    expect_losses(
        &losses,
        &[
            (
                "/choices/0/logprobs/content/0/bytes",
                LossKind::Approximated,
            ),
            (
                "/choices/0/logprobs/content/0/top_logprobs/0/bytes",
                LossKind::Approximated,
            ),
        ],
    );
}

#[test]
fn responses_include_logprobs_reports_the_include_entry_only() {
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "top_logprobs": 3,
            "include": ["message.output_text.logprobs"]
        }),
    );
    assert!(
        !loss_paths(&losses).contains(&"/logprobs"),
        "there is no top-level `/logprobs` field in a Responses request: {}",
        describe_losses(&losses)
    );
    expect_losses(
        &losses,
        &[
            ("/include/0", LossKind::Dropped),
            ("/top_logprobs", LossKind::Dropped),
        ],
    );
}

// ---------------------------------------------------------------------------
// Streaming edge cases and cross-layer repair
// ---------------------------------------------------------------------------

#[test]
fn chat_stream_incomplete_tool_calls_are_reported_for_responses() {
    let body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"a\\\":1}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, body, &options());
    assert!(output.contains("response.completed"), "{output}");
    expect_losses(
        &losses,
        &[("/choices/0/delta/tool_calls/0", LossKind::Dropped)],
    );
    let strict = ConversionOptions {
        strict: true,
        ..ConversionOptions::default()
    };
    assert!(matches!(
        convert_stream_result(OPENAI, RESPONSES, body, &strict),
        Err(nazgul::Error::Lossy { .. })
    ));
}

#[test]
fn chat_stream_tool_arguments_before_id_and_name_are_preserved() {
    let body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"a\\\":1}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, body, &options());
    let done = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.output_item.done")
        .expect("tool item done");
    assert_eq!(done["item"]["arguments"], "{\"a\":1}", "{output}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.description.contains("empty tool arguments")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_snapshot_refusal_reports_the_anthropic_approximation() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"message\",\"id\":\"msg\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"refusal\",\"refusal\":\"no\"}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    assert!(output.contains("\"text\":\"no\""), "{output}");
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("refusal")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_out_of_order_tool_results_are_relocated_once() {
    let request = json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "q"},
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "f", "arguments": "{}"},
            {"role": "user", "content": "chatter"},
            {"type": "function_call_output", "call_id": "call_1", "output": "real result"}
        ]
    });
    let (body, losses) = convert_input(RESPONSES, ANTHROPIC, &request);
    let results: Vec<serde_json::Value> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter(|block| block["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 1, "{body}");
    assert_eq!(results[0]["content"], "real result", "{body}");
    expect_losses(&losses, &[("/input/3", LossKind::Reordered)]);

    let (chat, _) = convert_input(RESPONSES, OPENAI, &request);
    let tool_message = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("tool message");
    assert_eq!(tool_message["content"], "real result", "{chat}");
}

#[test]
fn responses_stream_empty_tool_arguments_report_synthesis() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"\"}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    for target in [OPENAI, ANTHROPIC] {
        let (_, losses) = convert_stream(RESPONSES, target, body, &options());
        expect_losses(&losses, &[("/output/0/arguments", LossKind::Synthesized)]);
    }
}

#[test]
fn responses_done_only_function_call_is_recovered() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"x\\\":1}\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (chat, losses) = convert_stream(RESPONSES, OPENAI, body, &options());
    assert!(chat.contains("call_1"), "{chat}");
    assert!(chat.contains("{\\\"x\\\":1}"), "{chat}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.description.contains("tool")),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, _) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    assert!(anthropic.contains("call_1"), "{anthropic}");
    assert!(anthropic.contains("\"name\":\"f\""), "{anthropic}");
}

#[test]
fn cache_ttl_upgrade_loss_points_at_the_source_breakpoint() {
    let request = json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": [
                {"type": "text", "text": "a", "prompt_cache_breakpoint": {"mode": "explicit"}},
                {"type": "text", "text": "b", "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "12h"}}
            ]}
        ]
    });
    let (body, losses) = convert_input(OPENAI, ANTHROPIC, &request);
    assert_eq!(
        body["messages"][0]["content"][0]["cache_control"]["ttl"],
        "1h"
    );
    expect_losses(
        &losses,
        &[(
            "/messages/0/content/0/prompt_cache_breakpoint",
            LossKind::Approximated,
        )],
    );
}

#[test]
fn responses_text_metadata_loss_names_the_actual_target() {
    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [{"role": "assistant", "content": [{
                "type": "output_text",
                "text": "hi",
                "annotations": [{"type": "url_citation", "url": "https://x"}],
                "logprobs": [{"token": "hi", "logprob": -0.1, "bytes": [104, 105], "top_logprobs": []}]
            }]}]
        }),
    );
    let annotations = losses
        .iter()
        .find(|loss| loss.path == "/input/0/content/0/annotations")
        .expect("annotations loss");
    assert!(
        annotations.description.contains("OpenAI Chat Completions"),
        "{}",
        annotations.description
    );
    let logprobs = losses
        .iter()
        .find(|loss| loss.path == "/input/0/content/0/logprobs")
        .expect("logprobs loss");
    assert!(
        logprobs.description.contains("OpenAI Chat Completions"),
        "{}",
        logprobs.description
    );
}

#[test]
fn responses_tool_without_strict_reports_the_tool_object() {
    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "x",
            "tools": [{"type": "function", "name": "f", "parameters": {"type": "object"}}]
        }),
    );
    expect_losses(&losses, &[("/tools/0", LossKind::Approximated)]);
    assert!(
        !loss_paths(&losses).contains(&"/tools/0/strict"),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Target schema validity
// ---------------------------------------------------------------------------

#[test]
fn openai_json_object_is_dropped_for_anthropic() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {"type": "json_object"}
        }),
    );
    assert!(
        body.get("output_config").is_none() || body["output_config"].get("format").is_none(),
        "{body}"
    );
    expect_losses(&losses, &[("/response_format", LossKind::Dropped)]);
}

#[test]
fn openai_json_schema_is_closed_for_anthropic() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "out",
                    "strict": true,
                    "schema": {"type": "object", "properties": {"a": {"type": "string"}}}
                }
            }
        }),
    );
    assert_eq!(
        body["output_config"]["format"]["schema"]["additionalProperties"], false,
        "{body}"
    );
    expect_losses(
        &losses,
        &[("/response_format/json_schema/schema", LossKind::Synthesized)],
    );
}

#[test]
fn anthropic_optional_properties_become_openai_nullable() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "name": "t",
                "strict": true,
                "input_schema": {
                    "type": "object",
                    "properties": {"a": {"type": "string"}, "b": {"type": "string"}},
                    "required": ["a"],
                    "additionalProperties": false
                }
            }]
        }),
    );
    let parameters = &body["tools"][0]["function"]["parameters"];
    assert_eq!(parameters["properties"]["b"]["anyOf"][0]["type"], "string");
    assert_eq!(parameters["properties"]["b"]["anyOf"][1]["type"], "null");
    assert_eq!(parameters["required"], json!(["a", "b"]));
    expect_losses(
        &losses,
        &[("/tools/0/input_schema/properties/b", LossKind::Approximated)],
    );
}

#[test]
fn responses_tool_parameters_are_forced_to_object_schema() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "function", "name": "noop", "parameters": {}}]
        }),
    );
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    expect_losses(
        &losses,
        &[("/tools/0/parameters/type", LossKind::Synthesized)],
    );

    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "function", "name": "noop", "parameters": {"type": "string"}}]
        }),
    );
    assert_eq!(body["tools"][0]["input_schema"], json!({"type": "object"}));
    expect_losses(&losses, &[("/tools/0/parameters", LossKind::Invalid)]);
}

#[test]
fn anthropic_document_titles_follow_length_limits() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "file", "file": {"filename": "", "file_data": "data:application/pdf;base64,JVBERi0="}}
            ]}]
        }),
    );
    assert!(body["messages"][0]["content"][0].get("title").is_none());
    expect_losses(
        &losses,
        &[("/messages/0/content/0/file/filename", LossKind::Invalid)],
    );

    let long = format!("{}.pdf", "a".repeat(501));
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "file", "file": {"filename": long, "file_data": "JVBERi0="}}
            ]}]
        }),
    );
    let title = body["messages"][0]["content"][0]["title"]
        .as_str()
        .expect("title");
    assert_eq!(title.chars().count(), 500);
    expect_losses(
        &losses,
        &[(
            "/messages/0/content/0/file/filename",
            LossKind::Approximated,
        )],
    );
}

#[test]
fn responses_long_tool_ids_are_sanitized_consistently() {
    let long_id = "call_".to_owned() + &"x".repeat(70);
    let (body, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "run"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": long_id, "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": long_id, "content": "ok"}
            ]
        }),
    );
    let call = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("function_call");
    let output = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .expect("function_call_output");
    let call_id = call["call_id"].as_str().expect("call_id");
    assert!(call_id.chars().count() <= 64);
    assert_eq!(output["call_id"], call_id);
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Invalid
            && loss.path.contains("tool_calls")
            && loss.path.ends_with("/id")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_tool_names_are_sanitized() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "custom", "custom": {"name": "my tool.v2"}}]
        }),
    );
    let name = body["tools"][0]["name"].as_str().expect("name");
    assert!(
        name.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
        "{name}"
    );
    assert!(name.chars().count() <= 128);
    expect_losses(&losses, &[("/tools/0/custom/name", LossKind::Approximated)]);
}

#[test]
fn anthropic_disabled_thinking_overrides_effort() {
    for target in [OPENAI, RESPONSES] {
        let (body, losses) = convert_input(
            ANTHROPIC,
            target,
            &json!({
                "model": "m",
                "max_tokens": 64,
                "messages": [{"role": "user", "content": "hi"}],
                "thinking": {"type": "disabled"},
                "output_config": {"effort": "high"}
            }),
        );
        let effort = if target == OPENAI {
            body["reasoning_effort"].as_str()
        } else {
            body["reasoning"]["effort"].as_str()
        };
        assert_eq!(effort, Some("none"), "{body}");
        expect_losses(&losses, &[("/output_config/effort", LossKind::Dropped)]);
    }
}

#[test]
fn prewarm_maps_between_responses_and_anthropic() {
    let (anthropic, _) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({"model": "m", "input": "long prompt", "prompt_cache_options": {"prewarm": true}}),
    );
    assert_eq!(anthropic["max_tokens"], 0);

    let (responses, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({"model": "m", "max_tokens": 0, "messages": [{"role": "user", "content": "hi"}]}),
    );
    assert_eq!(responses["prompt_cache_options"]["prewarm"], true);
    assert!(responses.get("max_output_tokens").is_none());
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({"model": "m", "input": "long prompt", "prompt_cache_options": {"prewarm": true}}),
    );
    assert!(
        losses.iter().any(|loss| loss.path.contains("prewarm")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_four_breakpoints_use_openai_explicit_mode() {
    let request = json!({
        "model": "m",
        "max_tokens": 64,
        "system": [{"type": "text", "text": "s", "cache_control": {"type": "ephemeral"}}],
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "a", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "b", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "c", "cache_control": {"type": "ephemeral"}}
        ]}]
    });
    for target in [OPENAI, RESPONSES] {
        let (body, _) = convert_input(ANTHROPIC, target, &request);
        assert_eq!(
            body["prompt_cache_options"]["mode"], "explicit",
            "{target}: {body}"
        );
    }
}

#[test]
fn tool_capability_fields_round_trip_between_anthropic_and_responses() {
    let (anthropic, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "run"},
                {"type": "function_call", "call_id": "c1", "name": "f",
                 "arguments": "{}", "caller": {"type": "direct"}}
            ],
            "tools": [{
                "type": "function", "name": "f", "parameters": {"type": "object"},
                "defer_loading": true, "allowed_callers": ["direct"]
            }]
        }),
    );
    assert_eq!(anthropic["tools"][0]["defer_loading"], true);
    assert_eq!(anthropic["tools"][0]["allowed_callers"], json!(["direct"]));
    let tool_use = anthropic["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_use")
        .expect("tool_use");
    assert_eq!(tool_use["caller"], json!({"type": "direct"}));
    assert!(
        !losses.iter().any(|loss| loss.path.contains("defer_loading")
            || loss.path.contains("allowed_callers")
            || loss.path.ends_with("/caller")),
        "{}",
        describe_losses(&losses)
    );

    let (responses, _) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [
                {"role": "user", "content": "run"},
                {"role": "assistant", "content": [{
                    "type": "tool_use", "id": "c1", "name": "f", "input": {},
                    "caller": {"type": "direct"}
                }]}
            ],
            "tools": [{
                "name": "f", "input_schema": {"type": "object"},
                "defer_loading": true, "allowed_callers": ["direct"]
            }]
        }),
    );
    assert_eq!(responses["tools"][0]["defer_loading"], true);
    assert_eq!(responses["tools"][0]["allowed_callers"], json!(["direct"]));
    let call = responses["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("function_call");
    assert_eq!(call["caller"], json!({"type": "direct"}));
}

#[test]
fn tool_result_cache_breakpoint_moves_to_the_text_part() {
    let request = json!({
        "model": "m",
        "max_tokens": 64,
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {}}]},
            {"role": "user", "content": [{
                "type": "tool_result", "tool_use_id": "t", "content": "ok",
                "cache_control": {"type": "ephemeral"}
            }]}
        ]
    });
    let (chat, losses) = convert_input(ANTHROPIC, OPENAI, &request);
    let tool_message = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("tool message");
    assert_eq!(
        tool_message["content"][0]["prompt_cache_breakpoint"]["mode"],
        "explicit"
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path.ends_with("/cache_control")),
        "{}",
        describe_losses(&losses)
    );

    let (responses, _) = convert_input(ANTHROPIC, RESPONSES, &request);
    let output = responses["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .expect("function_call_output");
    assert_eq!(
        output["output"][0]["prompt_cache_breakpoint"]["mode"],
        "explicit"
    );
}

#[test]
fn flattened_content_documents_report_title_and_cache_control() {
    let request = json!({
        "model": "m",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": [{
            "type": "document",
            "title": "t",
            "context": "c",
            "source": {"type": "content", "content": [{"type": "text", "text": "inside"}]},
            "cache_control": {"type": "ephemeral"}
        }]}]
    });
    for target in [OPENAI, RESPONSES] {
        let (_, losses) = convert_input(ANTHROPIC, target, &request);
        expect_losses(
            &losses,
            &[
                ("/messages/0/content/0/title", LossKind::Dropped),
                ("/messages/0/content/0/cache_control", LossKind::Dropped),
            ],
        );
    }
}

#[test]
fn truncated_responses_stream_uses_a_valid_error_code() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let failed = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.failed")
        .expect("response.failed");
    assert_eq!(failed["response"]["error"]["code"], "server_error");
}

#[test]
fn anthropic_delta_usage_has_no_service_tier() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
        "event: response.content_part.added\ndata: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\",\"annotations\":[],\"logprobs\":[]}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Hi\",\"logprobs\":[]}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"service_tier\":\"priority\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\",\"annotations\":[],\"logprobs\":[]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    let delta = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "message_delta")
        .expect("message_delta");
    assert!(delta["usage"].get("service_tier").is_none(), "{delta}");
    expect_losses(&losses, &[("/response/service_tier", LossKind::Dropped)]);
}

#[test]
fn chat_stream_reasoning_drop_reports_the_source_field() {
    let stream = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"why\"},\"finish_reason\":null}]}\n\n";
    let options = ConversionOptions {
        thinking: ThinkingField::Drop,
        ..ConversionOptions::default()
    };
    let (_, losses) = convert_stream_with_options(OPENAI, RESPONSES, stream, options);
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Dropped
            && loss.path.ends_with("/delta/reasoning_content")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn non_leading_developer_loss_points_at_the_message() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "developer", "content": "be terse"},
                {"role": "user", "content": "go"}
            ]
        }),
    );
    expect_losses(&losses, &[("/messages/1/role", LossKind::Approximated)]);
}

#[test]
fn anthropic_standard_speed_maps_to_the_default_tier() {
    for target in [OPENAI, RESPONSES] {
        let (body, _) = convert_input(
            ANTHROPIC,
            target,
            &json!({
                "model": "m",
                "max_tokens": 64,
                "speed": "standard",
                "messages": [{"role": "user", "content": "hi"}]
            }),
        );
        assert_eq!(body["service_tier"], "default", "{target}: {body}");
    }
}

// ---------------------------------------------------------------------------
// Stream target validity and loss provenance
// ---------------------------------------------------------------------------

#[test]
fn responses_tool_result_breakpoint_uses_openai_schema() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {}}]},
                {"role": "user", "content": [{
                    "type": "tool_result", "tool_use_id": "t", "content": "ok",
                    "cache_control": {"type": "ephemeral", "ttl": "1h"}
                }]}
            ]
        }),
    );
    let breakpoint = &body["input"][2]["output"][0]["prompt_cache_breakpoint"];
    assert_eq!(breakpoint["mode"], "explicit", "{body}");
    assert!(breakpoint.get("type").is_none(), "{body}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path.ends_with("/cache_control")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_stream_tool_names_are_sanitized() {
    let chat = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"my tool\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, chat, &options());
    expect_losses(
        &losses,
        &[(
            "/choices/0/delta/tool_calls/0/function/name",
            LossKind::Approximated,
        )],
    );

    let responses = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"my tool\",\"arguments\":\"{}\"}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"my tool\",\"arguments\":\"{}\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, responses, &options());
    expect_losses(&losses, &[("/item/name", LossKind::Approximated)]);
}

#[test]
fn responses_target_output_call_ids_are_sanitized() {
    let long_id = format!("call_{}", "x".repeat(70));
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": null, "tool_calls": [{
                    "id": long_id, "type": "function",
                    "function": {"name": "f", "arguments": "{}"}
                }]},
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    let call_id = body["output"][0]["call_id"].as_str().expect("call_id");
    assert!(call_id.chars().count() <= 64);
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid && loss.path.ends_with("/id")),
        "{}",
        describe_losses(&losses)
    );

    let stream = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n";
    let (output, _) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let added = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.output_item.added")
        .expect("item added");
    assert!(
        added["item"]["call_id"]
            .as_str()
            .expect("call_id")
            .chars()
            .count()
            <= 64
    );
}

#[test]
fn anthropic_tool_choice_follows_a_sanitized_tool_name() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "function", "name": "my tool", "parameters": {"type": "object"}}],
            "tool_choice": {"type": "function", "name": "my tool"}
        }),
    );
    let tool_name = body["tools"][0]["name"].as_str().expect("tool name");
    assert_eq!(body["tool_choice"]["type"], "tool");
    assert_eq!(body["tool_choice"]["name"], tool_name);
    assert!(
        !losses.iter().any(|loss| loss.path == "/tool_choice"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_tool_definitions_and_history_use_the_same_name() {
    let long_name = "n".repeat(150);
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [
                {"type": "function_call", "call_id": "c1", "name": long_name,
                 "arguments": "{}"}
            ],
            "tools": [{
                "type": "function", "name": long_name, "parameters": {"type": "object"}
            }]
        }),
    );
    let tool_name = body["tools"][0]["name"].as_str().expect("tool name");
    let tool_use_name = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_use")
        .and_then(|block| block["name"].as_str().map(str::to_owned))
        .expect("tool_use name");
    assert_eq!(tool_name, tool_use_name);
    assert!(tool_name.chars().count() <= 128);
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/input/0/name" && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn streamed_tool_callers_are_preserved_in_both_directions() {
    let responses = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{}\",\"caller\":{\"type\":\"direct\"}}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{}\",\"caller\":{\"type\":\"direct\"},\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (anthropic, _) = convert_stream(RESPONSES, ANTHROPIC, responses, &options());
    assert!(
        anthropic.contains("\"caller\":{\"type\":\"direct\"}"),
        "{anthropic}"
    );

    let anthropic_stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"f\",\"input\":{},\"caller\":{\"type\":\"direct\"}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _) = convert_stream(ANTHROPIC, RESPONSES, anthropic_stream, &options());
    let added = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.output_item.added")
        .expect("item added");
    assert_eq!(added["item"]["caller"], json!({"type": "direct"}));
}

#[test]
fn prewarm_conflicts_with_stream_and_structured_output_are_reported() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "cache me",
            "stream": true,
            "prompt_cache_options": {"prewarm": true}
        }),
    );
    assert!(body.get("stream").is_none(), "{body}");
    expect_losses(&losses, &[("/stream", LossKind::Dropped)]);

    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "cache me",
            "prompt_cache_options": {"prewarm": true},
            "text": {"format": {"type": "json_schema", "name": "o", "schema": {"type": "object"}}}
        }),
    );
    assert!(
        body.get("output_config").is_none() || body["output_config"].get("format").is_none(),
        "{body}"
    );
    expect_losses(&losses, &[("/text/format", LossKind::Dropped)]);
}

#[test]
fn failed_response_uses_its_code_when_type_is_absent() {
    let failed = json!({
        "id": "r", "object": "response", "created_at": 1, "status": "failed",
        "model": "m", "output": [],
        "error": {"code": "rate_limit_exceeded", "message": "slow"}
    });
    let (chat, losses) = convert_output(RESPONSES, OPENAI, &failed);
    assert_eq!(chat["error"]["type"], "rate_limit_exceeded", "{chat}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized && loss.path == "/error/type"),
        "{}",
        describe_losses(&losses)
    );
    let (anthropic, _) = convert_output(RESPONSES, ANTHROPIC, &failed);
    assert_eq!(
        anthropic["error"]["type"], "rate_limit_error",
        "{anthropic}"
    );
}

#[test]
fn tool_name_loss_paths_use_the_source_subfield() {
    let (_, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {"name": "my tool", "parameters": {"type": "object"}}}],
            "tool_choice": {"type": "function", "function": {"name": "my tool"}}
        }),
    );
    for path in ["/tools/0/function/name", "/tool_choice/function/name"] {
        assert!(
            loss_paths(&losses).contains(&path),
            "missing {path}: {}",
            describe_losses(&losses)
        );
    }

    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [
                {"type": "function_call", "call_id": "call.a:b", "name": "f", "arguments": "{}"}
            ]
        }),
    );
    assert!(
        loss_paths(&losses).contains(&"/input/0/call_id"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn tool_result_breakpoint_moves_to_an_image_part() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {}}]},
                {"role": "user", "content": [{
                    "type": "tool_result", "tool_use_id": "t",
                    "content": [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}],
                    "cache_control": {"type": "ephemeral"}
                }]}
            ]
        }),
    );
    let output = &body["input"][2]["output"];
    assert_eq!(
        output[0]["prompt_cache_breakpoint"]["mode"], "explicit",
        "{body}"
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path.ends_with("/cache_control")),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Stream replay and schema interoperability
// ---------------------------------------------------------------------------

#[test]
fn terminal_reasoning_snapshot_does_not_duplicate_the_thinking_block() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[]}}\n\n",
        "event: response.reasoning_text.delta\ndata: {\"type\":\"response.reasoning_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"think\"}\n\n",
        "event: response.reasoning_text.done\ndata: {\"type\":\"response.reasoning_text.done\",\"item_id\":\"rs_1\",\"output_index\":0,\"content_index\":0,\"text\":\"think\"}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[],\"content\":[{\"type\":\"reasoning_text\",\"text\":\"think\"}],\"encrypted_content\":\"sig\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[],\"content\":[{\"type\":\"reasoning_text\",\"text\":\"think\"}],\"encrypted_content\":\"sig\",\"status\":\"completed\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    let starts: Vec<_> = stream_data(&output)
        .into_iter()
        .filter(|frame| {
            frame["type"] == "content_block_start" && frame["content_block"]["type"] == "thinking"
        })
        .collect();
    assert_eq!(starts.len(), 1, "{output}");
    assert!(output.contains("\"signature\":\"sig\""), "{output}");
    expect_losses(&losses, &[("/response/created_at", LossKind::Dropped)]);
    assert!(has_loss(&losses, "/output/0/id", LossKind::Dropped));
}

#[test]
fn done_only_tool_call_is_not_replayed_twice() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"x\\\":1}\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"x\\\":1}\",\"status\":\"completed\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (chat, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    let calls: usize = stream_data(&chat)
        .into_iter()
        .flat_map(|frame| {
            frame["choices"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .flat_map(|choice| {
                    choice["delta"]["tool_calls"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        })
        .filter(|call| call["id"] == "call_1")
        .count();
    assert_eq!(calls, 1, "{chat}");

    let (anthropic, _) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    let starts = stream_data(&anthropic)
        .into_iter()
        .filter(|frame| {
            frame["type"] == "content_block_start" && frame["content_block"]["type"] == "tool_use"
        })
        .count();
    assert_eq!(starts, 1, "{anthropic}");
}

#[test]
fn openai_strict_schema_merges_all_of() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "type": "object",
                "properties": {
                    "a": {"allOf": [{"type": "string"}, {"minLength": 1}]}
                }
            }}}
        }),
    );
    assert_eq!(
        body["text"]["format"]["schema"]["properties"]["a"]["anyOf"][0]["type"], "string",
        "{body}"
    );
    assert!(
        losses.iter().any(|loss| loss.path.ends_with("/allOf")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_instructions_array_becomes_a_system_prompt() {
    let (body, _) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "instructions": [{"role": "developer", "content": [
                {"type": "input_text", "text": "Answer in French"}
            ]}],
            "input": "hi"
        }),
    );
    assert_eq!(body["system"][0]["text"], "Answer in French", "{body}");
}

#[test]
fn tool_argument_strings_preserve_number_precision() {
    let arguments = r#"{"big":123456789012345678901,"n":1e2}"#;
    let (responses, _) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": null, "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "f", "arguments": arguments}
                }]},
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert_eq!(responses["output"][0]["arguments"], arguments);

    let (chat, _) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r", "object": "response", "created_at": 1, "status": "completed",
            "model": "m",
            "output": [{"type": "function_call", "id": "fc_1", "call_id": "call_1",
                        "name": "f", "arguments": arguments, "status": "completed"}],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
        }),
    );
    assert_eq!(
        chat["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        arguments
    );
}

#[test]
fn flat_provider_error_bodies_are_converted() {
    let (body, _) = convert_output(
        ANTHROPIC,
        OPENAI,
        &json!({
            "request_id": "r1",
            "code": "InvalidParameter",
            "message": "Model not exist."
        }),
    );
    assert_eq!(body["error"]["message"], "Model not exist.", "{body}");
    validate_openai_error(&body);
}

// ---------------------------------------------------------------------------
// Anthropic 2026-10-21 surface and target limits
// ---------------------------------------------------------------------------

#[test]
fn anthropic_target_drops_removed_sampling_parameters() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.5,
            "top_p": 0.9
        }),
    );
    assert!(body.get("temperature").is_none(), "{body}");
    assert!(body.get("top_p").is_none(), "{body}");
    expect_losses(
        &losses,
        &[
            ("/temperature", LossKind::Dropped),
            ("/top_p", LossKind::Dropped),
        ],
    );
}

#[test]
fn anthropic_target_drops_structured_output_for_prefill() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "question"},
                {"role": "assistant", "content": "The answer is"}
            ],
            "text": {"format": {"type": "json_schema", "name": "o", "schema": {"type": "object"}}}
        }),
    );
    assert!(
        body.get("output_config").is_none() || body["output_config"].get("format").is_none(),
        "{body}"
    );
    expect_losses(&losses, &[("/text/format", LossKind::Dropped)]);
}

#[test]
fn anthropic_target_strips_unsupported_schema_keywords() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "o",
                    "strict": true,
                    "schema": {
                        "type": "object",
                        "properties": {
                            "a": {
                                "type": "array",
                                "items": {"type": "string"},
                                "minItems": 2,
                                "oneOf": [{"minItems": 1}, {"maxItems": 5}]
                            }
                        }
                    }
                }
            }
        }),
    );
    let property = &body["output_config"]["format"]["schema"]["properties"]["a"];
    assert!(property.get("minItems").is_none(), "{body}");
    assert!(property.get("oneOf").is_none(), "{body}");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/properties/a/minItems")),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/properties/a/oneOf")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_target_disables_strict_mode_when_complexity_limits_are_exceeded() {
    let tools: Vec<Value> = (0..21)
        .map(|index| {
            json!({
                "type": "function",
                "function": {
                    "name": format!("f{index}"),
                    "parameters": {"type": "object", "properties": {"x": {"type": "string"}}},
                    "strict": true
                }
            })
        })
        .collect();
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": tools
        }),
    );
    assert_eq!(body["tools"].as_array().unwrap().len(), 21);
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool.get("strict") != Some(&Value::Bool(true))),
        "{body}"
    );
    expect_losses(&losses, &[("/tools", LossKind::Approximated)]);

    let properties: Map<String, Value> = (0..25)
        .map(|index| (format!("p{index}"), json!({"type": "string"})))
        .collect();
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {"type": "object", "properties": properties}}
            }
        }),
    );
    assert!(
        body.get("output_config").is_none() || body["output_config"].get("format").is_none(),
        "{body}"
    );
    assert!(
        losses.iter().any(
            |loss| loss.kind == LossKind::Approximated && loss.path.contains("response_format")
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn openai_strict_schema_drops_unsupported_format_and_root_any_of() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "type": "object",
                "properties": {"u": {"type": "string", "format": "uri"}}
            }}}
        }),
    );
    assert!(
        body["text"]["format"]["schema"]["properties"]["u"]
            .get("format")
            .is_none(),
        "{body}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/properties/u/format")),
        "{}",
        describe_losses(&losses)
    );

    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "anyOf": [
                    {"type": "object", "properties": {"a": {"type": "string"}}},
                    {"type": "object", "properties": {"b": {"type": "string"}}}
                ]
            }}}
        }),
    );
    assert_eq!(body["text"]["format"]["strict"], false, "{body}");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/format/schema")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn allowed_callers_are_mapped_between_domains() {
    let (responses, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "name": "f",
                "input_schema": {"type": "object"},
                "allowed_callers": ["direct", "code_execution_20250825"]
            }]
        }),
    );
    assert_eq!(
        responses["tools"][0]["allowed_callers"],
        json!(["direct", "programmatic"])
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/allowed_callers/1")),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "function",
                "name": "f",
                "parameters": {"type": "object"},
                "allowed_callers": ["programmatic"]
            }]
        }),
    );
    assert!(
        anthropic["tools"][0].get("allowed_callers").is_none(),
        "{anthropic}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped
                && loss.path.ends_with("/allowed_callers/0")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn allowed_tools_references_follow_sanitized_names() {
    let long_name = "a".repeat(70);
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "function",
                "name": long_name,
                "parameters": {"type": "object"}
            }],
            "tool_choice": {
                "type": "allowed_tools",
                "mode": "auto",
                "tools": [{"type": "function", "name": long_name}]
            }
        }),
    );
    let definition = chat["tools"][0]["function"]["name"]
        .as_str()
        .expect("definition name");
    let reference = chat["tool_choice"]["allowed_tools"]["tools"][0]["function"]["name"]
        .as_str()
        .expect("reference name");
    assert_eq!(definition, reference);
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tool_choice/tools/0/name"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_allowed_tools_losses_use_the_flat_source_path() {
    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tool_choice": {
                "type": "allowed_tools",
                "mode": "auto",
                "tools": [{"type": "web_search"}]
            }
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tool_choice/tools/0"),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.starts_with("/tool_choice/allowed_tools")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn audio_stream_deltas_are_mapped_between_openai_streams() {
    let responses = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.audio.delta\ndata: {\"type\":\"response.audio.delta\",\"delta\":\"QUJD\"}\n\n",
        "event: response.audio.transcript.delta\ndata: {\"type\":\"response.audio.transcript.delta\",\"delta\":\"hello\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (chat, _) = convert_stream(RESPONSES, OPENAI, responses, &options());
    let frames = stream_data(&chat);
    let audio: Vec<&Value> = frames
        .iter()
        .filter_map(|frame| frame["choices"][0]["delta"].get("audio"))
        .collect();
    assert!(audio.iter().any(|audio| audio["data"] == "QUJD"), "{chat}");
    assert!(
        audio.iter().any(|audio| audio["transcript"] == "hello"),
        "{chat}"
    );

    let chat_stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"audio\":{\"id\":\"a1\",\"data\":\"QUJD\",\"expires_at\":123,\"transcript\":\"hi\"}},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (responses, losses) = convert_stream(OPENAI, RESPONSES, chat_stream, &options());
    let frames = stream_data(&responses);
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "response.audio.delta" && frame["delta"] == "QUJD"),
        "{responses}"
    );
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "response.audio.transcript.delta"
                && frame["delta"] == "hi"),
        "{responses}"
    );
    for frame in frames.iter().filter(|frame| {
        frame["type"]
            .as_str()
            .is_some_and(|kind| kind.starts_with("response.audio"))
    }) {
        assert_eq!(frame["response_id"], "c1", "{frame}");
    }
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "response.audio.transcript.done"),
        "{responses}"
    );
    assert!(
        frames
            .iter()
            .any(|frame| frame["type"] == "response.audio.done"),
        "{responses}"
    );
    expect_losses(
        &losses,
        &[
            ("/choices/0/delta/audio/id", LossKind::Dropped),
            ("/choices/0/delta/audio/expires_at", LossKind::Dropped),
        ],
    );
}

#[test]
fn loss_descriptions_name_the_actual_target() {
    let (_, losses) = convert_output(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "id": "m1", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "text", "text": "hi"}],
            "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1},
            "container": {"id": "c"}
        }),
    );
    let container = losses
        .iter()
        .find(|loss| loss.path == "/container")
        .expect("container loss");
    assert!(
        container.description.contains("OpenAI Responses"),
        "{}",
        container.description
    );

    let (_, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null,
                 "function_call": {"name": "f", "arguments": "{}"}}
            ]
        }),
    );
    let legacy = losses
        .iter()
        .find(|loss| loss.path.ends_with("/function_call"))
        .expect("legacy function call loss");
    assert!(
        legacy.description.contains("OpenAI Responses"),
        "{}",
        legacy.description
    );
}

#[test]
fn anthropic_target_removes_recursive_schema_refs() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "o",
                    "schema": {
                        "type": "object",
                        "properties": {"child": {"$ref": "#/$defs/node"}},
                        "$defs": {
                            "node": {
                                "type": "object",
                                "properties": {"next": {"$ref": "#/$defs/node"}}
                            }
                        }
                    }
                }
            }
        }),
    );
    assert!(
        !serde_json::to_string(&body).unwrap().contains("\"$ref\""),
        "{body}"
    );
    assert!(
        losses.iter().any(|loss| loss.path.ends_with("/$ref")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_tool_choice_rename_reports_the_choice_path() {
    let long_name = "n".repeat(150);
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "function", "name": long_name,
                "parameters": {"type": "object"}
            }],
            "tool_choice": {"type": "function", "name": long_name}
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tool_choice/name" && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_terminal_only_stream_starts_target_streams() {
    let stream = "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello\",\"annotations\":[],\"logprobs\":[]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n";
    for target in [OPENAI, ANTHROPIC] {
        let (output, losses) = convert_stream(RESPONSES, target, stream, &options());
        assert!(output.contains("Hello"), "{target}: {output}");
        assert!(
            losses
                .iter()
                .any(|loss| loss.path == "/response" && loss.kind == LossKind::Synthesized),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
    let (chat, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(chat.contains("\"content\":\"Hello\""), "{chat}");
}

// ---------------------------------------------------------------------------
// Property and conformance regressions
// ---------------------------------------------------------------------------

#[test]
fn responses_stream_preserves_raw_tool_arguments_for_chat() {
    let arguments = r#"{"big":123456789012345678901,"a":1,"a":2}"#;
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"__ARGS__\"}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"__ARGS__\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let stream = stream.replace("__ARGS__", &arguments.replace('"', "\\\""));
    let (chat, losses) = convert_stream(RESPONSES, OPENAI, &stream, &options());
    let calls = stream_data(&chat);
    let emitted = calls
        .iter()
        .find_map(|frame| {
            frame["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .filter(|_| true)
        })
        .expect("arguments");
    assert_eq!(emitted, arguments, "{chat}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid && loss.path.ends_with("/arguments")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_tool_input_precision_loss_is_reported() {
    let arguments = r#"{"big":123456789012345678901,"a":1,"a":2}"#;
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "f", "arguments": arguments}
                }]},
                {"role": "tool", "tool_call_id": "call_1", "content": "ok"}
            ]
        }),
    );
    assert!(
        losses.iter().any(
            |loss| loss.path == "/messages/1/tool_calls/0/function/arguments"
                && loss.kind == LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_strict_tool_schema_loss_paths_include_function() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {
                "name": "f",
                "parameters": {
                    "type": "object",
                    "properties": {"x": {"type": "integer", "minimum": 1}},
                    "additionalProperties": false
                },
                "strict": true
            }}]
        }),
    );
    assert!(
        body["tools"][0]["input_schema"]["properties"]["x"]
            .get("minimum")
            .is_none(),
        "{body}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tools/0/function/parameters/properties/x/minimum"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn openai_strict_drops_an_all_of_any_of_branch_without_failing_strict() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "allOf": [
                    {"type": "object", "properties": {"a": {"type": "string"}}},
                    {"anyOf": [{"required": ["a"]}, {"required": ["b"]}]}
                ]
            }}}
        }),
    );
    assert_eq!(body["text"]["format"]["strict"], true, "{body}");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/allOf/1/anyOf")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_schema_strips_more_unsupported_keywords() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {
                "name": "f",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "s": {"type": "string", "minLength": 1, "maxLength": 5},
                        "b": {"type": "string", "format": "binary"}
                    },
                    "additionalProperties": false
                },
                "strict": true
            }}]
        }),
    );
    let schema = &body["tools"][0]["input_schema"];
    assert!(
        schema["properties"]["s"].get("minLength").is_none(),
        "{body}"
    );
    assert!(
        schema["properties"]["s"].get("maxLength").is_none(),
        "{body}"
    );
    assert!(schema["properties"]["b"].get("format").is_none(), "{body}");
    expect_losses(
        &losses,
        &[
            (
                "/tools/0/function/parameters/properties/s/minLength",
                LossKind::Approximated,
            ),
            (
                "/tools/0/function/parameters/properties/b/format",
                LossKind::Approximated,
            ),
        ],
    );

    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "object",
                    "properties": {"a": {"type": "string"}},
                    "anyOf": [{"required": ["a"]}]
                }}
            }
        }),
    );
    assert!(
        body["output_config"]["format"]["schema"]
            .get("anyOf")
            .is_none(),
        "{body}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/schema/anyOf")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_custom_definition_names_match_allowed_tool_references() {
    let long_name = format!("custom-{}", "x".repeat(90));
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "custom", "name": long_name.clone(), "format": {"type": "text"}}],
            "tool_choice": {
                "type": "allowed_tools",
                "mode": "auto",
                "tools": [{"type": "custom", "name": long_name.clone()}]
            }
        }),
    );
    let definition = chat["tools"][0]["custom"]["name"]
        .as_str()
        .expect("definition name");
    let reference = chat["tool_choice"]["allowed_tools"]["tools"][0]["custom"]["name"]
        .as_str()
        .expect("reference name");
    assert_eq!(definition, reference);
    // Chat Completions custom tool names are not constrained by the function
    // name pattern or length limit.
    assert_eq!(definition, long_name);
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/tools/0/name" && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_stream_tool_names_are_sanitized_for_responses() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"my tool\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let added = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.output_item.added")
        .expect("item added");
    let name = added["item"]["name"].as_str().expect("name");
    assert!(
        name.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
        "{name}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/choices/0/delta/tool_calls/0/function/name"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn flat_provider_error_extra_fields_are_reported() {
    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &json!({
            "code": "c",
            "message": "m",
            "status": "error",
            "detail": {"x": 1}
        }),
    );
    validate_openai_error(&body);
    expect_losses(
        &losses,
        &[
            ("/status", LossKind::Dropped),
            ("/detail", LossKind::Dropped),
        ],
    );
}

#[test]
fn interleaved_instruction_items_report_reordering() {
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "instructions": [
                {"role": "developer", "content": [{"type": "input_text", "text": "DEV"}]},
                "TAIL"
            ],
            "input": "hi"
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Reordered && loss.path.starts_with("/instructions")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn prewarm_dropping_the_token_limit_is_reported() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "max_output_tokens": 100,
            "prompt_cache_options": {"mode": "implicit", "prewarm": true}
        }),
    );
    assert_eq!(body["max_tokens"], 0);
    expect_losses(&losses, &[("/max_output_tokens", LossKind::Dropped)]);
}

#[test]
fn all_of_conflict_loss_points_at_the_source_branch() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "allOf": [
                    {"properties": {"a": {"type": "string"}}},
                    {"properties": {"a": {"type": "integer"}}}
                ]
            }}}
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.contains("/allOf/") && loss.path.ends_with("/properties/a")),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Provider-observed regressions
// ---------------------------------------------------------------------------

#[test]
fn chat_logprobs_are_aligned_with_message_content() {
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "391"},
                "finish_reason": "stop",
                "logprobs": {"content": [
                    {"token": "reason", "logprob": -0.1, "bytes": [114], "top_logprobs": []},
                    {"token": "391", "logprob": -0.2, "bytes": [51, 57, 49], "top_logprobs": []},
                    {"token": "</s>", "logprob": -0.3, "bytes": [60], "top_logprobs": []}
                ]}
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    let logprobs = &body["output"][0]["content"][0]["logprobs"];
    assert_eq!(logprobs.as_array().unwrap().len(), 1, "{body}");
    assert_eq!(logprobs[0]["token"], "391");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/choices/0/logprobs/content"),
        "{}",
        describe_losses(&losses)
    );

    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"391\"},\"finish_reason\":null,\"logprobs\":{\"content\":[{\"token\":\"reason\",\"logprob\":-0.1,\"bytes\":[114],\"top_logprobs\":[]},{\"token\":\"391\",\"logprob\":-0.2,\"bytes\":[51,57,49],\"top_logprobs\":[]},{\"token\":\"</s>\",\"logprob\":-0.3,\"bytes\":[60],\"top_logprobs\":[]}]}}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let delta = stream_data(&output)
        .into_iter()
        .find(|frame| frame["type"] == "response.output_text.delta")
        .expect("text delta");
    assert_eq!(delta["delta"], "391");
    assert_eq!(delta["logprobs"].as_array().unwrap().len(), 1, "{delta}");
    assert_eq!(delta["logprobs"][0]["token"], "391");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/choices/0/logprobs/content"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_schema_external_refs_are_removed() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "object",
                    "properties": {"a": {"$ref": "https://example.com/s.json"}}
                }}
            }
        }),
    );
    assert!(
        body["output_config"]["format"]["schema"]["properties"]["a"]
            .get("$ref")
            .is_none(),
        "{body}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/properties/a/$ref")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_schema_preserves_simple_patterns() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "object",
                    "properties": {
                        "code": {"type": "string", "pattern": "^[A-Z]{3}$"}
                    }
                }}
            }
        }),
    );
    assert_eq!(
        body["output_config"]["format"]["schema"]["properties"]["code"]["pattern"],
        "^[A-Z]{3}$"
    );
    assert!(
        !losses.iter().any(|loss| loss.path.ends_with("/pattern")),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Specification regressions
// ---------------------------------------------------------------------------

#[test]
fn anthropic_union_complexity_counts_type_arrays_and_aggregates() {
    let properties: Map<String, Value> = (0..17)
        .map(|index| (format!("p{index}"), json!({"type": ["string", "null"]})))
        .collect();
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {
                "name": "f",
                "parameters": {"type": "object", "properties": properties},
                "strict": true
            }}]
        }),
    );
    assert!(
        body["tools"][0].get("strict") != Some(&Value::Bool(true)),
        "{body}"
    );
    expect_losses(&losses, &[("/tools", LossKind::Approximated)]);
}

#[test]
fn prewarm_downgrades_forced_tool_choice() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "prompt_cache_options": {"prewarm": true},
            "tools": [{"type": "function", "name": "f", "parameters": {"type": "object"}}],
            "tool_choice": "required"
        }),
    );
    assert_eq!(body["max_tokens"], 0);
    assert_eq!(body["tool_choice"]["type"], "auto");
    expect_losses(&losses, &[("/tool_choice", LossKind::Approximated)]);
}

#[test]
fn mid_conversation_system_messages_are_repositioned() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "a"},
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "b"}
            ]
        }),
    );
    assert!(
        !body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "system"),
        "{body}"
    );
    expect_losses(&losses, &[("/messages/1/role", LossKind::Approximated)]);
}

#[test]
fn openai_misalignment_error_details_survive_between_openai_protocols() {
    let misalignment = json!({
        "review_target": "t",
        "error_type": "potentially_unintended_data_access",
        "detailed_explanation": "why",
        "steer": {"message": "don't"}
    });
    let (body, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({"error": {
            "type": "invalid_request_error",
            "message": "blocked",
            "param": null,
            "code": "moderation_blocked",
            "misalignment": misalignment
        }}),
    );
    support::responses::validate_responses_error(&body);
    assert_eq!(body["error"]["misalignment"], misalignment);
    assert!(
        !losses.iter().any(|loss| loss.path.contains("misalignment")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_schema_strips_word_boundaries_and_complex_values() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "object",
                    "properties": {
                        "a": {"type": "string", "pattern": "\\bfoo\\b"},
                        "b": {"enum": [{"x": 1}, {"y": 2}]},
                        "c": {"const": {"x": 1}}
                    },
                    "minContains": 1
                }}
            }
        }),
    );
    let schema = &body["output_config"]["format"]["schema"];
    assert!(schema["properties"]["a"].get("pattern").is_none(), "{body}");
    assert!(schema["properties"]["b"].get("enum").is_none(), "{body}");
    assert!(schema["properties"]["c"].get("const").is_none(), "{body}");
    assert!(schema.get("minContains").is_none(), "{body}");
    for suffix in ["/a/pattern", "/b/enum", "/c/const", "/minContains"] {
        assert!(
            losses.iter().any(|loss| loss.path.ends_with(suffix)),
            "missing {suffix}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn custom_tool_names_stay_referenced_across_openai_protocols() {
    let (responses, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "custom", "custom": {"name": "my tool"}}],
            "tool_choice": {"type": "custom", "custom": {"name": "my tool"}}
        }),
    );
    let definition = responses["tools"][0]["name"].as_str().expect("definition");
    assert_eq!(responses["tool_choice"]["type"], "custom");
    assert_eq!(responses["tool_choice"]["name"], definition);
    // Responses custom tool names are not constrained by the function name
    // pattern or length limit, so the source name is preserved verbatim.
    assert_eq!(definition, "my tool");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/tools/0/custom/name" && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_user_id_limit_counts_characters() {
    let user_id = "汉".repeat(200);
    let (body, _losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "user": user_id
        }),
    );
    assert_eq!(
        body["metadata"]["user_id"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        200
    );
}

#[test]
fn legacy_function_call_synthetic_id_is_reported() {
    let (body, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null,
                 "function_call": {"name": "f", "arguments": "{}"}}
            ]
        }),
    );
    assert!(body["input"][1]["call_id"].as_str().is_some(), "{body}");
    expect_losses(
        &losses,
        &[("/messages/1/function_call/id", LossKind::Synthesized)],
    );
}

#[test]
fn responses_stream_async_field_is_reported() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{}\",\"async\":true}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{}\",\"async\":true,\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    expect_losses(&losses, &[("/item/async", LossKind::Dropped)]);
}

#[test]
fn responses_stream_created_at_is_reported_for_anthropic() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Hi\",\"logprobs\":[]}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    expect_losses(&losses, &[("/response/created_at", LossKind::Dropped)]);
}

#[test]
fn chat_tool_messages_flatten_text_documents() {
    let (body, _losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "q"},
                {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": [
                    {"type": "input_file", "filename": "a.txt",
                     "file_data": "data:text/plain;base64,aGVsbG8="}
                ]}
            ]
        }),
    );
    let serialized = serde_json::to_string(&body).unwrap();
    assert!(serialized.contains("hello"), "{body}");
}

#[test]
fn responses_annotation_loss_names_anthropic() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: response.output_text.annotation.added\ndata: {\"type\":\"response.output_text.annotation.added\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"annotation_index\":0,\"annotation\":{\"type\":\"url_citation\",\"url\":\"https://x\",\"title\":\"t\",\"start_index\":0,\"end_index\":1}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    let annotation = losses
        .iter()
        .find(|loss| loss.path == "/annotation")
        .expect("annotation loss");
    assert!(
        annotation.description.contains("Anthropic Messages"),
        "{}",
        annotation.description
    );
}

#[test]
fn leading_developer_message_names_are_reported() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "developer", "name": "dev", "content": "be terse"},
                {"role": "user", "content": "hi"}
            ]
        }),
    );
    expect_losses(&losses, &[("/messages/0/name", LossKind::Dropped)]);
}

#[test]
fn prefill_trailing_whitespace_is_trimmed() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": "Answer: "}
            ]
        }),
    );
    assert_eq!(body["messages"][1]["content"][0]["text"], "Answer:");
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("prefill")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn prewarm_uses_a_non_whitespace_placeholder_and_shared_breakpoint() {
    let (body, _losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "instructions": "You are helpful",
            "prompt_cache_options": {"prewarm": true}
        }),
    );
    assert_eq!(body["max_tokens"], 0);
    assert_ne!(body["messages"][0]["content"][0]["text"], " ");
    assert!(body.get("cache_control").is_none(), "{body}");
    assert_eq!(
        body["system"][0]["cache_control"]["type"], "ephemeral",
        "{body}"
    );
}

// ---------------------------------------------------------------------------
// Additional property regressions
// ---------------------------------------------------------------------------

#[test]
fn late_chat_content_is_closed_before_anthropic_message_delta() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" world\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, ANTHROPIC, stream, &options());
    let frames = stream_data(&output);
    let stop = frames
        .iter()
        .rposition(|frame| frame["type"] == "content_block_stop")
        .expect("content_block_stop");
    let delta = frames
        .iter()
        .position(|frame| frame["type"] == "message_delta")
        .expect("message_delta");
    assert!(stop < delta, "{output}");
}

#[test]
fn anthropic_schema_drops_max_contains() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "array",
                    "items": {"type": "string"},
                    "contains": {"type": "string"},
                    "maxContains": 3
                }}
            }
        }),
    );
    assert!(
        body["output_config"]["format"]["schema"]
            .get("maxContains")
            .is_none(),
        "{body}"
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/maxContains")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn format_only_complexity_does_not_report_a_tools_loss() {
    let properties: Map<String, Value> = (0..25)
        .map(|index| (format!("p{index}"), json!({"type": "string"})))
        .collect();
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "type": "object",
                    "properties": properties
                }}
            }
        }),
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/tools"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn metadata_user_id_loss_points_at_the_source_field() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "metadata": {"user_id": "b".repeat(600)}
        }),
    );
    expect_losses(&losses, &[("/metadata/user_id", LossKind::Approximated)]);
}

#[test]
fn multipart_prefill_whitespace_is_trimmed_not_dropped() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Answer: "},
                    {"type": "text", "text": "\t"}
                ]}
            ]
        }),
    );
    assert_eq!(body["messages"][1]["role"], "assistant");
    assert_eq!(body["messages"][1]["content"][0]["text"], "Answer:");
    assert!(
        losses
            .iter()
            .any(|loss| loss.description.contains("whitespace")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn consecutive_mid_conversation_system_messages_stay_system() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "a"},
                {"role": "system", "content": "A"},
                {"role": "system", "content": "B"},
                {"role": "assistant", "content": "c"}
            ]
        }),
    );
    assert_eq!(body["messages"][1]["role"], "system", "{body}");
    assert_eq!(body["messages"][2]["role"], "system", "{body}");
    assert!(
        !losses.iter().any(|loss| loss.path.ends_with("/role")),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Additional specification regressions
// ---------------------------------------------------------------------------

#[test]
fn anthropic_long_tool_names_keep_forced_tool_choice_for_responses() {
    let name = "a".repeat(65);
    let (body, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "name": name,
                "description": "d",
                "input_schema": {"type": "object"}
            }],
            "tool_choice": {"type": "tool", "name": name}
        }),
    );
    assert_eq!(body["tools"][0]["name"], name);
    assert_eq!(body["tool_choice"]["type"], "function");
    assert_eq!(body["tool_choice"]["name"], name);
    assert!(
        !losses.iter().any(|loss| loss.path == "/tool_choice"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn prompt_cache_comparison_round_trips_between_anthropic_and_responses() {
    let (responses, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "diagnostics": {"previous_message_id": "msg_prev"}
        }),
    );
    assert_eq!(
        responses["prompt_cache_options"]["comparison_response_id"],
        "msg_prev"
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.starts_with("/diagnostics")),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "prompt_cache_options": {"comparison_response_id": "resp_prev"}
        }),
    );
    assert_eq!(anthropic["diagnostics"]["previous_message_id"], "resp_prev");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.ends_with("/comparison_response_id")),
        "{}",
        describe_losses(&losses)
    );

    // An explicit null opts into diagnostics without a comparison response and
    // must survive the conversion.
    let (responses, _) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "diagnostics": {"previous_message_id": null}
        }),
    );
    assert!(
        responses["prompt_cache_options"]["comparison_response_id"].is_null(),
        "{responses}"
    );
}

#[test]
fn prompt_cache_diagnostics_are_mapped_between_anthropic_and_responses() {
    let (responses, losses) = convert_output(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "m",
            "content": [{"type": "text", "text": "x"}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "diagnostics": {
                "cache_miss_reason": {
                    "type": "messages_changed",
                    "cache_missed_input_tokens": 5
                }
            },
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }),
    );
    assert_eq!(responses["prompt_cache_diagnostics"]["type"], "cache_miss");
    assert_eq!(
        responses["prompt_cache_diagnostics"]["reason"],
        "input_changed"
    );
    assert_eq!(
        responses["prompt_cache_diagnostics"]["cache_missed_tokens"],
        5
    );
    assert!(
        has_loss(
            &losses,
            "/diagnostics/cache_miss_reason",
            LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, losses) = convert_output(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "id": "r",
            "object": "response",
            "created_at": 1,
            "status": "completed",
            "model": "m",
            "output": [],
            "prompt_cache_diagnostics": {
                "type": "cache_miss",
                "reason": "model_changed",
                "cache_missed_tokens": 5
            },
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "total_tokens": 2
            }
        }),
    );
    assert_eq!(
        anthropic["diagnostics"]["cache_miss_reason"]["type"],
        "model_changed"
    );
    assert_eq!(
        anthropic["diagnostics"]["cache_miss_reason"]["cache_missed_input_tokens"],
        5
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/prompt_cache_diagnostics"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn web_search_usage_maps_to_responses_tool_usage() {
    let (responses, losses) = convert_output(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "m",
            "content": [{"type": "text", "text": "x"}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "server_tool_use": {
                    "web_search_requests": 3,
                    "web_fetch_requests": 2
                }
            }
        }),
    );
    assert_eq!(responses["tool_usage"]["web_search"]["num_requests"], 3);
    assert_eq!(responses["tool_usage"]["image_gen"]["total_tokens"], 0);
    assert!(
        has_loss(
            &losses,
            "/usage/server_tool_use/web_fetch_requests",
            LossKind::Dropped
        ),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, losses) = convert_output(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "id": "r",
            "object": "response",
            "created_at": 1,
            "status": "completed",
            "model": "m",
            "output": [],
            "tool_usage": {
                "image_gen": {
                    "input_tokens": 0,
                    "input_tokens_details": {"text_tokens": 0, "image_tokens": 0},
                    "output_tokens": 0,
                    "total_tokens": 0
                },
                "web_search": {"num_requests": 3}
            },
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "total_tokens": 2
            }
        }),
    );
    assert_eq!(
        anthropic["usage"]["server_tool_use"]["web_search_requests"],
        3
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/tool_usage"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn streaming_web_search_usage_maps_to_responses_tool_usage() {
    let stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1,\"server_tool_use\":{\"web_search_requests\":2}}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _) = convert_stream(ANTHROPIC, RESPONSES, stream, &options());
    assert!(
        output.contains("\"tool_usage\":{\"image_gen\":{\"input_tokens\":0"),
        "{output}"
    );
    assert!(
        output.contains("\"web_search\":{\"num_requests\":2}"),
        "{output}"
    );

    let stream = concat!(
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello\",\"annotations\":[],\"logprobs\":[]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"tool_usage\":{\"image_gen\":{\"input_tokens\":0,\"input_tokens_details\":{\"text_tokens\":0,\"image_tokens\":0},\"output_tokens\":0,\"total_tokens\":0},\"web_search\":{\"num_requests\":2}}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    assert!(output.contains("\"web_search_requests\":2"), "{output}");
    assert!(output.contains("\"web_fetch_requests\":0"), "{output}");
}

#[test]
fn responses_namespace_tools_are_flattened_for_other_targets() {
    let (anthropic, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "namespace",
                "name": "crm",
                "description": "CRM tools",
                "tools": [
                    {"type": "function", "name": "get", "parameters": {"type": "object"}},
                    {"type": "custom", "name": "write"}
                ]
            }]
        }),
    );
    let tools = anthropic["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 2, "{anthropic}");
    assert_eq!(tools[0]["name"], "crm__get");
    assert_eq!(tools[1]["name"], "crm__write");
    assert!(
        has_loss(&losses, "/tools/0", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn loss_messages_name_the_actual_target_protocol() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        RESPONSES,
        &json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "container": "c1"
        }),
    );
    let container = losses
        .iter()
        .find(|loss| loss.path == "/container")
        .expect("container loss");
    assert!(
        container.description.contains("OpenAI Responses"),
        "{}",
        container.description
    );

    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [{
                "role": "user",
                "content": [{
                    "type": "input_file",
                    "filename": "a.pdf",
                    "file_data": "data:application/pdf;base64,AAAA",
                    "detail": "high"
                }]
            }]
        }),
    );
    let detail = losses
        .iter()
        .find(|loss| loss.path.ends_with("/detail"))
        .expect("detail loss");
    assert!(
        detail.description.contains("OpenAI Chat Completions"),
        "{}",
        detail.description
    );
}

#[test]
fn function_name_rewrites_report_pattern_violations() {
    let (_, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "type": "function",
                "function": {"name": "a.b", "parameters": {"type": "object"}}
            }]
        }),
    );
    let name_loss = losses
        .iter()
        .find(|loss| loss.path == "/tools/0/function/name")
        .expect("tool name loss");
    assert!(
        name_loss.description.contains("pattern"),
        "{}",
        name_loss.description
    );
    assert!(
        !name_loss.description.contains("limit"),
        "{}",
        name_loss.description
    );
}

#[test]
fn long_custom_tool_names_are_not_function_sanitized() {
    let name = "c".repeat(100);
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "custom", "name": name}],
            "tool_choice": {"type": "custom", "name": name}
        }),
    );
    assert_eq!(chat["tools"][0]["custom"]["name"], name);
    assert_eq!(chat["tool_choice"]["custom"]["name"], name);
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.ends_with("/name") && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Additional provider-observed regressions
// ---------------------------------------------------------------------------

#[test]
fn chat_logprobs_split_inside_a_utf8_character_align_by_bytes() {
    let logprobs = json!({
        "content": [
            {"token": "你好", "logprob": -0.1, "bytes": [228, 189, 160, 229, 165, 189], "top_logprobs": []},
            {"token": "\\xf0\\x9f\\x99", "logprob": -0.1, "bytes": [240, 159, 153], "top_logprobs": []},
            {"token": "\\x82", "logprob": -0.1, "bytes": [130], "top_logprobs": []}
        ],
        "refusal": null
    });
    let (responses, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "你好🙂"},
                "finish_reason": "stop",
                "logprobs": logprobs.clone()
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    let parts = responses["output"][0]["content"]
        .as_array()
        .expect("content");
    assert_eq!(parts[0]["logprobs"].as_array().expect("logprobs").len(), 3);
    assert!(
        !losses.iter().any(|loss| loss.path.contains("logprobs")),
        "{}",
        describe_losses(&losses)
    );

    let stream = format!(
        "data: {{\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"你好🙂\"}},\"finish_reason\":null,\"logprobs\":{}}}]}}\n\n\
         data: {{\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\",\"logprobs\":null}}]}}\n\n\
         data: [DONE]\n\n",
        logprobs
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, &stream, &options());
    let frames = stream_data(&output);
    let delta = frames
        .iter()
        .find(|frame| frame["type"] == "response.output_text.delta")
        .expect("text delta");
    assert_eq!(delta["logprobs"].as_array().expect("logprobs").len(), 3);
    assert!(
        !losses.iter().any(|loss| loss.path.contains("logprobs")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_missing_tool_output_call_id_is_dropped_with_a_loss() {
    let request = json!({
        "model": "m",
        "input": [
            {"role": "user", "content": "go"},
            {"type": "function_call_output", "output": "ok"}
        ],
        "max_output_tokens": 64
    });
    for target in [OPENAI, ANTHROPIC] {
        let (body, losses) = convert_input(RESPONSES, target, &request);
        let messages = body["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 1, "{target}: {body}");
        assert!(
            has_loss(&losses, "/input/1", LossKind::Dropped),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn anthropic_image_noop_transformations_report_no_loss() {
    for transformations in [Value::Null, json!({})] {
        let request = json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "source": {"type": "url", "url": "https://e.com/a.png"}, "transformations": transformations}
            ]}]
        });
        for target in [OPENAI, RESPONSES] {
            let (_, losses) = convert_input(ANTHROPIC, target, &request);
            assert!(
                !losses
                    .iter()
                    .any(|loss| loss.path.ends_with("/transformations")),
                "{target}: {}",
                describe_losses(&losses)
            );
        }
    }
}

#[test]
fn chat_null_audio_reports_no_loss() {
    let response = json!({
        "id": "c1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hi", "audio": null},
            "finish_reason": "stop",
            "logprobs": null
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    for target in [RESPONSES, ANTHROPIC] {
        let (_, losses) = convert_output(OPENAI, target, &response);
        assert!(
            !losses.iter().any(|loss| loss.path.ends_with("/audio")),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
}

// ---------------------------------------------------------------------------
// Additional regressions
// ---------------------------------------------------------------------------

#[test]
fn large_json_numbers_survive_anthropic_to_openai() {
    let source: Value = serde_json::from_str(
        r#"{"model":"m","max_tokens":64,
            "messages":[{"role":"user","content":"go"},
                        {"role":"assistant","content":[
                          {"type":"tool_use","id":"t1","name":"f",
                           "input":{"big":123456789012345678901,"n":1e2}}]}],
            "tools":[{"name":"f","input_schema":{"type":"object","properties":{
              "id":{"type":"integer","enum":[123456789012345678901]}}}}]}"#,
    )
    .expect("source json");
    let (body, losses) = convert_input(ANTHROPIC, OPENAI, &source);
    let arguments = body["messages"][1]["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .expect("arguments");
    assert!(arguments.contains("123456789012345678901"), "{arguments}");
    let enum_value = &body["tools"][0]["function"]["parameters"]["properties"]["id"]["enum"][0];
    assert_eq!(enum_value.to_string(), "123456789012345678901", "{body}");
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.contains("arguments") || loss.path.contains("enum")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_server_tool_usage_contains_both_counters() {
    let response = json!({
        "id": "r",
        "object": "response",
        "created_at": 1,
        "status": "completed",
        "model": "m",
        "output": [],
        "tool_usage": {
            "image_gen": {
                "input_tokens": 0,
                "input_tokens_details": {"text_tokens": 0, "image_tokens": 0},
                "output_tokens": 0,
                "total_tokens": 0
            },
            "web_search": {"num_requests": 1}
        },
        "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    });
    let (body, losses) = convert_output(RESPONSES, ANTHROPIC, &response);
    assert_eq!(body["usage"]["server_tool_use"]["web_search_requests"], 1);
    assert_eq!(body["usage"]["server_tool_use"]["web_fetch_requests"], 0);
    assert!(
        has_loss(
            &losses,
            "/usage/server_tool_use/web_fetch_requests",
            LossKind::Synthesized
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn nested_all_of_loss_paths_resolve_in_the_source() {
    let (_, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "name": "f",
                "strict": true,
                "input_schema": {
                    "type": "object",
                    "properties": {"a": {"type": "string"}},
                    "allOf": [{
                        "type": "object",
                        "properties": {"b": {"type": "string"}},
                        "allOf": [{"type": "string", "additionalProperties": true}]
                    }]
                }
            }]
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tools/0/input_schema/allOf/0/allOf/0/additionalProperties"),
        "{}",
        describe_losses(&losses)
    );

    let (_, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "name": "f",
                "strict": true,
                "input_schema": {
                    "type": "object",
                    "properties": {"a": {"type": "string"}},
                    "allOf": [{"allOf": [{
                        "type": "object",
                        "properties": {"a": {"type": "integer"}}
                    }]}]
                }
            }]
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tools/0/input_schema/allOf/0/allOf/0/properties/a"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn empty_assistant_turn_is_preserved_for_responses() {
    let (body, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": null},
                {"role": "user", "content": "again"}
            ]
        }),
    );
    let input = body["input"].as_array().expect("input");
    assert_eq!(input.len(), 3, "{body}");
    assert_eq!(input[1]["role"], "assistant");
    assert_eq!(input[1]["content"], "");
    assert!(
        has_loss(&losses, "/messages/1", LossKind::Synthesized),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_prefill_json_object_loss_path_resolves() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_completion_tokens": 16,
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": "pre"}
            ],
            "response_format": {"type": "json_object"}
        }),
    );
    assert!(
        has_loss(&losses, "/response_format", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/response_format/json_schema"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn legacy_function_call_stream_loss_paths_resolve() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"function_call\":{\"name\":\"f\",\"arguments\":\"{\\\"a\\\":1\"}},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"function_call\":{\"arguments\":\"}x\"}},\"finish_reason\":\"function_call\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (responses, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    assert!(
        !losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid && loss.path.contains("arguments")),
        "both OpenAI protocols carry raw argument strings: {}",
        describe_losses(&losses)
    );
    assert!(responses.contains("{\\\"a\\\":1}x"), "{responses}");

    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, stream, &options());
    let invalid = losses
        .iter()
        .find(|loss| loss.kind == LossKind::Invalid && loss.path.contains("arguments"))
        .expect("invalid arguments loss");
    assert_eq!(
        invalid.path,
        "/choices/0/delta/function_call/arguments",
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn streaming_null_logprobs_bytes_align_with_token_text() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null,\"logprobs\":{\"content\":[{\"token\":\"Hi\",\"logprob\":-0.2,\"bytes\":null,\"top_logprobs\":[{\"token\":\"Ho\",\"logprob\":-1.0,\"bytes\":null}]}],\"refusal\":null}}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\",\"logprobs\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let frames = stream_data(&output);
    let delta = frames
        .iter()
        .find(|frame| frame["type"] == "response.output_text.delta")
        .expect("text delta");
    assert_eq!(delta["logprobs"].as_array().expect("logprobs").len(), 1);
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/choices/0/logprobs/content"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn inconsistent_chat_finish_reason_is_reported() {
    let (_, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "done"},
                "finish_reason": "tool_calls",
                "logprobs": null
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert!(
        has_loss(&losses, "/choices/0/finish_reason", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_without_message_item_has_resolvable_loss_paths() {
    let (_, losses) = convert_output(
        RESPONSES,
        OPENAI,
        &json!({
            "id": "r",
            "object": "response",
            "created_at": 1,
            "status": "completed",
            "model": "m",
            "output": [
                {"type": "reasoning", "id": "rs_1", "summary": [],
                 "content": [{"type": "reasoning_text", "text": "a"}]},
                {"type": "reasoning", "id": "rs_2", "summary": [],
                 "content": [{"type": "reasoning_text", "text": "b"}]}
            ],
            "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
        }),
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/content"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn openai_error_request_id_is_preserved_for_anthropic() {
    for (from, body) in [
        (
            OPENAI,
            json!({
                "request_id": "req_1",
                "error": {"type": "invalid_request_error", "message": "bad"}
            }),
        ),
        (
            RESPONSES,
            json!({
                "request_id": "req_2",
                "error": {"type": "invalid_request_error", "message": "bad"}
            }),
        ),
    ] {
        let (converted, losses) = convert_output(from, ANTHROPIC, &body);
        assert_eq!(
            converted["request_id"], body["request_id"],
            "{from}: {converted}"
        );
        assert!(
            !losses.iter().any(|loss| loss.path == "/request_id"),
            "{from}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn cache_breakpoint_overflow_keeps_latest_writes() {
    let mut parts = Vec::new();
    for index in 0..5 {
        parts.push(json!({
            "type": "text",
            "text": format!("block{index}"),
            "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "30m"}
        }));
    }
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": parts}],
            "prompt_cache_options": {"mode": "explicit", "ttl": "30m"}
        }),
    );
    let content = body["messages"][0]["content"].as_array().expect("content");
    assert!(content[0].get("cache_control").is_none(), "{body}");
    for part in &content[1..] {
        assert!(part.get("cache_control").is_some(), "{body}");
    }
    assert!(
        has_loss(
            &losses,
            "/messages/0/content/0/prompt_cache_breakpoint",
            LossKind::Dropped
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn implicit_cache_breakpoint_overflow_keeps_latest_three() {
    let mut parts = Vec::new();
    for index in 0..5 {
        parts.push(json!({
            "type": "text",
            "text": format!("block{index}"),
            "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "30m"}
        }));
    }
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": parts}],
            "prompt_cache_options": {"mode": "implicit", "ttl": "30m"}
        }),
    );
    let content = body["messages"][0]["content"].as_array().expect("content");
    assert!(content[0].get("cache_control").is_none(), "{body}");
    assert!(content[1].get("cache_control").is_none(), "{body}");
    for part in &content[2..] {
        assert!(part.get("cache_control").is_some(), "{body}");
    }
    assert!(
        has_loss(
            &losses,
            "/messages/0/content/1/prompt_cache_breakpoint",
            LossKind::Dropped
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_top_logprobs_without_include_stays_inert() {
    for top in [0, 3] {
        let (chat, losses) = convert_input(
            RESPONSES,
            OPENAI,
            &json!({"model": "m", "input": "hi", "top_logprobs": top}),
        );
        assert!(chat.get("logprobs").is_none(), "top={top}: {chat}");
        assert!(chat.get("top_logprobs").is_none(), "top={top}: {chat}");
        assert!(
            !losses.iter().any(|loss| loss.path.contains("logprobs")),
            "top={top}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn default_prompt_cache_options_are_not_lossy() {
    for (from, options) in [
        (OPENAI, json!({})),
        (OPENAI, json!({"mode": "implicit"})),
        (RESPONSES, json!({})),
        (RESPONSES, json!({"prewarm": false})),
        (RESPONSES, json!({"mode": "implicit"})),
    ] {
        let body = if from == RESPONSES {
            json!({"model": "m", "input": "hi", "max_output_tokens": 64, "prompt_cache_options": options})
        } else {
            json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "prompt_cache_options": options})
        };
        let (converted, losses) = convert_input(from, ANTHROPIC, &body);
        assert!(
            converted.get("cache_control").is_none(),
            "{from} {options}: {converted}"
        );
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.starts_with("/prompt_cache_options")),
            "{from} {options}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn explicit_sampling_defaults_are_not_anthropic_losses() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_completion_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 1.0,
            "top_p": 1.0,
            "verbosity": "medium"
        }),
    );
    for path in ["/temperature", "/top_p", "/verbosity"] {
        assert!(
            !losses.iter().any(|loss| loss.path == path),
            "{path}: {}",
            describe_losses(&losses)
        );
    }

    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_completion_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.5,
            "verbosity": "low"
        }),
    );
    assert!(
        losses.iter().any(|loss| loss.path == "/temperature"),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        losses.iter().any(|loss| loss.path == "/verbosity"),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Additional regressions
// ---------------------------------------------------------------------------

#[test]
fn anthropic_fast_speed_maps_to_openai_priority_responses() {
    let (body, losses) = convert_output(
        ANTHROPIC,
        OPENAI,
        &json!({
            "id": "a",
            "type": "message",
            "role": "assistant",
            "model": "m",
            "content": [{"type": "text", "text": "hi"}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "service_tier": "standard",
                "speed": "fast"
            }
        }),
    );
    assert_eq!(body["service_tier"], "priority");
    assert!(
        has_loss(&losses, "/usage/service_tier", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        has_loss(&losses, "/usage/speed", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_namespace_collisions_are_qualified() {
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": [
                {"role": "user", "content": "hi"},
                {"type": "function_call", "call_id": "c1", "namespace": "crm",
                 "name": "get", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": "ok"}
            ],
            "tools": [
                {"type": "namespace", "name": "crm", "description": "CRM",
                 "tools": [{"type": "function", "name": "get", "parameters": {"type": "object"}}]},
                {"type": "namespace", "name": "billing", "description": "Billing",
                 "tools": [{"type": "function", "name": "get", "parameters": {"type": "object"}}]}
            ]
        }),
    );
    assert_eq!(chat["tools"][0]["function"]["name"], "crm__get");
    assert_eq!(chat["tools"][1]["function"]["name"], "billing__get");
    assert_eq!(
        chat["messages"][1]["tool_calls"][0]["function"]["name"],
        "crm__get"
    );
    assert!(
        has_loss(&losses, "/input/1/namespace", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn invalid_tool_arguments_are_preserved_for_openai_targets() {
    let arguments = r#"{"a":"#;
    let (responses, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function",
                     "function": {"name": "f", "arguments": arguments}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "ok"}
            ]
        }),
    );
    assert_eq!(responses["input"][1]["arguments"], arguments);
    assert!(
        !losses.iter().any(|loss| loss.path.contains("arguments")),
        "{}",
        describe_losses(&losses)
    );

    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function",
                     "function": {"name": "f", "arguments": arguments}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "ok"}
            ]
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid && loss.path.contains("arguments")),
        "Anthropic requires an object input: {}",
        describe_losses(&losses)
    );
}

#[test]
fn web_search_config_maps_between_openai_protocols() {
    let (responses, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "web_search_options": {
                "search_context_size": "low",
                "user_location": {
                    "type": "approximate",
                    "approximate": {"city": "Paris", "country": "FR"}
                }
            }
        }),
    );
    assert_eq!(responses["tools"][0]["type"], "web_search");
    assert_eq!(responses["tools"][0]["search_context_size"], "low");
    assert_eq!(responses["tools"][0]["user_location"]["city"], "Paris");
    assert!(
        !losses.iter().any(|loss| loss.path == "/web_search_options"),
        "{}",
        describe_losses(&losses)
    );

    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "search_context_size": "low",
                "user_location": {"type": "approximate", "city": "Paris", "country": "FR"}
            }]
        }),
    );
    assert_eq!(chat["web_search_options"]["search_context_size"], "low");
    assert_eq!(
        chat["web_search_options"]["user_location"]["approximate"]["city"],
        "Paris"
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/tools/0"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_hosted_web_search_maps_to_openai_protocols() {
    let anthropic = json!({
        "model": "m",
        "max_tokens": 32,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 3,
            "allowed_domains": ["a.com"],
            "user_location": {"type": "approximate", "city": "Paris", "country": "FR"}
        }]
    });
    let (responses, losses) = convert_input(ANTHROPIC, RESPONSES, &anthropic);
    assert_eq!(responses["tools"][0]["type"], "web_search");
    assert_eq!(
        responses["tools"][0]["filters"]["allowed_domains"][0],
        "a.com"
    );
    assert_eq!(responses["tools"][0]["user_location"]["city"], "Paris");
    assert!(
        has_loss(&losses, "/tools/0/max_uses", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );

    let (chat, losses) = convert_input(ANTHROPIC, OPENAI, &anthropic);
    assert_eq!(
        chat["web_search_options"]["user_location"]["approximate"]["city"],
        "Paris"
    );
    assert!(
        has_loss(&losses, "/tools/0/max_uses", LossKind::Dropped)
            && has_loss(&losses, "/tools/0/allowed_domains", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !chat["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "web_search")),
        "hosted web search must not be emitted as a function tool"
    );
}

#[test]
fn openai_hosted_web_search_maps_to_anthropic() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "search_context_size": "low",
                "filters": {"allowed_domains": ["a.com"]},
                "user_location": {"type": "approximate", "city": "Paris", "country": "FR"}
            }]
        }),
    );
    assert_eq!(body["tools"][0]["type"], "web_search_20250305");
    assert_eq!(body["tools"][0]["allowed_domains"][0], "a.com");
    assert_eq!(body["tools"][0]["user_location"]["city"], "Paris");
    assert!(
        has_loss(&losses, "/tools/0/search_context_size", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );

    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}],
            "web_search_options": {
                "search_context_size": "low",
                "user_location": {
                    "type": "approximate",
                    "approximate": {"city": "Paris", "country": "FR"}
                }
            }
        }),
    );
    assert_eq!(body["tools"][0]["type"], "web_search_20250305");
    assert_eq!(body["tools"][0]["user_location"]["city"], "Paris");
    assert!(
        has_loss(
            &losses,
            "/web_search_options/search_context_size",
            LossKind::Dropped
        ),
        "{}",
        describe_losses(&losses)
    );

    for (from, body) in [
        (
            OPENAI,
            json!({
                "model": "m",
                "max_completion_tokens": 32,
                "messages": [{"role": "user", "content": "hi"}],
                "web_search_options": {"search_context_size": "medium"}
            }),
        ),
        (
            RESPONSES,
            json!({
                "model": "m",
                "input": "hi",
                "max_output_tokens": 32,
                "tools": [{"type": "web_search", "search_context_size": "medium"}]
            }),
        ),
    ] {
        let (_, losses) = convert_input(from, ANTHROPIC, &body);
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.ends_with("/search_context_size")),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn anthropic_hosted_web_search_name_collision_is_reported() {
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "web_search",
                    "description": "client tool",
                    "parameters": {"type": "object", "properties": {}}
                }
            }],
            "web_search_options": {}
        }),
    );
    let tools = body["tools"].as_array().expect("client tool must survive");
    assert_eq!(tools.len(), 1);
    assert!(tools[0].get("type").is_none());
    assert!(
        has_loss(&losses, "/web_search_options", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_web_search_anthropic_defaults_location_type() {
    for location in [
        json!({"city": "Paris"}),
        json!({"type": null, "city": "Paris"}),
    ] {
        let (body, losses) = convert_input(
            RESPONSES,
            ANTHROPIC,
            &json!({
                "model": "m",
                "input": "hi",
                "tools": [{
                    "type": "web_search",
                    "user_location": location
                }]
            }),
        );
        assert_eq!(body["tools"][0]["user_location"]["type"], "approximate");
        assert_eq!(body["tools"][0]["user_location"]["city"], "Paris");
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.contains("user_location")),
            "{}",
            describe_losses(&losses)
        );
    }

    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "user_location": {"type": "exact", "city": "Paris"}
            }]
        }),
    );
    assert_eq!(body["tools"][0]["user_location"]["type"], "approximate");
    assert!(
        has_loss(&losses, "/tools/0/user_location/type", LossKind::Invalid),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_web_search_anthropic_enforces_location_limits() {
    let long_region = "r".repeat(300);
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "user_location": {
                    "type": "approximate",
                    "city": "",
                    "country": "USA",
                    "region": long_region,
                    "timezone": "Europe/Paris",
                    "extra": "x"
                }
            }]
        }),
    );
    let location = &body["tools"][0]["user_location"];
    assert!(location.get("city").is_none());
    assert!(location.get("country").is_none());
    assert_eq!(location["timezone"], "Europe/Paris");
    assert_eq!(location["region"].as_str().unwrap().chars().count(), 255);
    assert!(location.get("extra").is_none());
    for path in [
        "/tools/0/user_location/city",
        "/tools/0/user_location/country",
        "/tools/0/user_location/extra",
    ] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "missing {path}: {}",
            describe_losses(&losses)
        );
    }
    assert!(
        has_loss(
            &losses,
            "/tools/0/user_location/region",
            LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_web_search_anthropic_location_limits_use_nested_paths() {
    let long_region = "r".repeat(300);
    let (body, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}],
            "web_search_options": {
                "user_location": {
                    "type": "approximate",
                    "approximate": {
                        "city": "",
                        "country": "USA",
                        "region": long_region,
                        "timezone": "Europe/Paris"
                    }
                }
            }
        }),
    );
    let location = &body["tools"][0]["user_location"];
    assert!(location.get("city").is_none());
    assert!(location.get("country").is_none());
    assert_eq!(location["region"].as_str().unwrap().chars().count(), 255);
    assert_eq!(location["timezone"], "Europe/Paris");
    for path in [
        "/web_search_options/user_location/approximate/city",
        "/web_search_options/user_location/approximate/country",
    ] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "missing {path}: {}",
            describe_losses(&losses)
        );
    }
    assert!(
        has_loss(
            &losses,
            "/web_search_options/user_location/approximate/region",
            LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/web_search_options/user_location/city"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_hosted_web_search_tool_choice_is_not_dropped() {
    for (choice, expected) in [
        (json!({"type": "any"}), json!("required")),
        (
            json!({"type": "tool", "name": "web_search"}),
            json!({
                "type": "allowed_tools",
                "mode": "required",
                "tools": [{"type": "web_search"}]
            }),
        ),
    ] {
        let (body, losses) = convert_input(
            ANTHROPIC,
            RESPONSES,
            &json!({
                "model": "m",
                "max_tokens": 16,
                "messages": [{"role": "user", "content": "hi"}],
                "tools": [{"type": "web_search_20250305", "name": "web_search"}],
                "tool_choice": choice
            }),
        );
        assert_eq!(body["tool_choice"], expected);
        assert_eq!(body["tools"][0]["type"], "web_search");
        assert!(
            !losses.iter().any(|loss| loss.path == "/tool_choice"),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_hosted_web_search_tool_choice_maps_to_anthropic() {
    let body = json!({
        "model": "m",
        "max_tokens": 16,
        "input": "hi",
        "tools": [{"type": "web_search"}],
        "tool_choice": {"type": "web_search_preview"}
    });
    let (anthropic, losses) = convert_input(RESPONSES, ANTHROPIC, &body);
    assert_eq!(anthropic["tool_choice"]["type"], "tool");
    assert_eq!(anthropic["tool_choice"]["name"], "web_search");
    assert!(
        !losses.iter().any(|loss| loss.path == "/tool_choice"),
        "{}",
        describe_losses(&losses)
    );

    let (chat, losses) = convert_input(RESPONSES, OPENAI, &body);
    assert!(chat.get("tool_choice").is_none());
    assert!(
        losses.iter().any(|loss| loss.path == "/tool_choice"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_web_search_us_location_default_is_materialized() {
    for target in [ANTHROPIC, OPENAI] {
        let (body, losses) = convert_input(
            RESPONSES,
            target,
            &json!({
                "model": "m",
                "input": "hi",
                "tools": [{"type": "web_search"}]
            }),
        );
        let location = if target == ANTHROPIC {
            body["tools"][0]["user_location"].clone()
        } else {
            body["web_search_options"]["user_location"].clone()
        };
        assert_eq!(location["type"], "approximate");
        let country = if target == ANTHROPIC {
            location["country"].clone()
        } else {
            location["approximate"]["country"].clone()
        };
        assert_eq!(country, "US");
        assert!(
            has_loss(&losses, "/tools/0/user_location", LossKind::Synthesized),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn openai_web_search_without_location_opts_out_of_the_us_default() {
    for source in [ANTHROPIC, OPENAI] {
        let body = if source == ANTHROPIC {
            json!({
                "model": "m",
                "max_tokens": 16,
                "messages": [{"role": "user", "content": "hi"}],
                "tools": [{"type": "web_search_20250305", "name": "web_search"}]
            })
        } else {
            json!({
                "model": "m",
                "max_completion_tokens": 16,
                "messages": [{"role": "user", "content": "hi"}],
                "web_search_options": {}
            })
        };
        let (responses, losses) = convert_input(source, RESPONSES, &body);
        assert_eq!(
            responses["tools"][0]["user_location"],
            json!({"type": "approximate"})
        );
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.contains("user_location")),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn empty_responses_web_search_location_is_omitted_for_anthropic() {
    for location in [
        json!({"type": "approximate"}),
        json!({"type": "approximate", "city": null}),
    ] {
        let (body, losses) = convert_input(
            RESPONSES,
            ANTHROPIC,
            &json!({
                "model": "m",
                "input": "hi",
                "tools": [{"type": "web_search", "user_location": location}]
            }),
        );
        assert!(body["tools"][0].get("user_location").is_none());
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.contains("user_location")),
            "{}",
            describe_losses(&losses)
        );
    }

    let (body, _) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "user_location": {"type": "approximate", "city": null, "region": "IDF"}
            }]
        }),
    );
    let location = &body["tools"][0]["user_location"];
    assert_eq!(location["type"], "approximate");
    assert_eq!(location["region"], "IDF");
    assert!(location.get("city").is_none());
}

#[test]
fn hosted_web_search_choice_is_not_misattributed_to_a_function() {
    let body = json!({
        "model": "m",
        "input": "hi",
        "tools": [
            {
                "type": "function",
                "name": "web_search",
                "strict": false,
                "parameters": {"type": "object"}
            },
            {"type": "web_search_preview"}
        ],
        "tool_choice": {"type": "web_search_preview"}
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &body);
    assert!(chat.get("tool_choice").is_none());
    assert!(
        has_loss(&losses, "/tool_choice", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );

    let (anthropic, losses) = convert_input(RESPONSES, ANTHROPIC, &body);
    assert!(anthropic.get("tool_choice").is_none());
    assert!(
        has_loss(&losses, "/tool_choice", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_done_before_delta_does_not_duplicate_text() {
    let message = json!({
        "type": "message",
        "id": "msg_1",
        "role": "assistant",
        "status": "completed",
        "content": [{
            "type": "output_text",
            "text": "answer",
            "annotations": [],
            "logprobs": []
        }]
    });
    let stream = format!(
        concat!(
            "event: response.created\ndata: {}\n\n",
            "event: response.output_item.done\ndata: {}\n\n",
            "event: response.output_text.delta\ndata: {}\n\n",
            "event: response.completed\ndata: {}\n\n"
        ),
        json!({
            "type": "response.created",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "in_progress",
                "model": "m",
                "output": []
            }
        }),
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": message
        }),
        json!({
            "type": "response.output_text.delta",
            "item_id": "msg_1",
            "output_index": 0,
            "content_index": 0,
            "delta": "answer"
        }),
        json!({
            "type": "response.completed",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "completed",
                "model": "m",
                "output": [message],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
            }
        })
    );
    for target in [OPENAI, ANTHROPIC] {
        let (output, losses) = convert_stream(RESPONSES, target, &stream, &options());
        assert_eq!(output.matches("answer").count(), 1, "{}", output);
        assert!(
            !losses.iter().any(|loss| loss.path == "/delta"),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn responses_web_search_stream_losses_use_event_source_paths() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[]}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"id\":\"ws_1\",\"status\":\"in_progress\"}}\n\n",
        "event: response.web_search_call.in_progress\ndata: {\"type\":\"response.web_search_call.in_progress\",\"output_index\":0,\"item_id\":\"ws_1\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"web_search_call\",\"id\":\"ws_1\",\"status\":\"completed\"}]}}\n\n"
    );
    for target in [OPENAI, ANTHROPIC] {
        let (_, losses) = convert_stream(RESPONSES, target, stream, &options());
        assert!(
            losses.iter().any(|loss| loss.path == "/item"),
            "{}",
            describe_losses(&losses)
        );
        assert!(
            losses.iter().any(|loss| loss.path == "/type"),
            "{}",
            describe_losses(&losses)
        );
        assert!(
            !losses
                .iter()
                .any(|loss| matches!(loss.path.as_str(), "/events" | "/output" | "/output/0")),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn empty_responses_allowed_domains_is_lossless_for_chat() {
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "filters": {"allowed_domains": []}
            }]
        }),
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.contains("allowed_domains")),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        chat["web_search_options"].get("user_location").is_some(),
        "the Responses US default must still be materialized"
    );
}

#[test]
fn anthropic_response_inclusion_full_is_lossless() {
    for inclusion in ["full", "excluded"] {
        let (_, losses) = convert_input(
            ANTHROPIC,
            RESPONSES,
            &json!({
                "model": "m",
                "max_tokens": 16,
                "messages": [{"role": "user", "content": "hi"}],
                "tools": [{
                    "type": "web_search_20260318",
                    "name": "web_search",
                    "response_inclusion": inclusion
                }]
            }),
        );
        let path = "/tools/0/response_inclusion";
        if inclusion == "full" {
            assert!(
                !losses.iter().any(|loss| loss.path == path),
                "{}",
                describe_losses(&losses)
            );
        } else {
            assert!(
                has_loss(&losses, path, LossKind::Dropped),
                "{}",
                describe_losses(&losses)
            );
        }
    }
}

#[test]
fn chat_json_schema_name_loss_uses_the_nested_path_for_responses() {
    let long_name = "n".repeat(80);
    let (_, losses) = convert_input(
        OPENAI,
        RESPONSES,
        &json!({
            "model": "m",
            "max_completion_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": long_name,
                    "schema": {"type": "object"}
                }
            }
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/response_format/json_schema/name"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_implicit_store_is_a_synthesized_loss_for_anthropic() {
    let (_, losses) = convert_input(RESPONSES, ANTHROPIC, &json!({"model": "m", "input": "hi"}));
    assert!(
        has_loss(&losses, "/store", LossKind::Synthesized),
        "{}",
        describe_losses(&losses)
    );

    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({"model": "m", "input": "hi", "store": true}),
    );
    assert!(
        has_loss(&losses, "/store", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_external_web_access_true_is_a_lossless_default() {
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "web_search", "external_web_access": true}]
        }),
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.ends_with("/external_web_access")),
        "{}",
        describe_losses(&losses)
    );

    for target in [ANTHROPIC, OPENAI] {
        let (_, losses) = convert_input(
            RESPONSES,
            target,
            &json!({
                "model": "m",
                "input": "hi",
                "tools": [{"type": "web_search", "external_web_access": false}]
            }),
        );
        assert!(
            losses
                .iter()
                .any(|loss| loss.path == "/tools/0/external_web_access"),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn legacy_chat_function_name_losses_use_the_flat_source_path() {
    let long_name = "a".repeat(140);
    for target in [ANTHROPIC, RESPONSES] {
        let (_, losses) = convert_input(
            OPENAI,
            target,
            &json!({
                "model": "m",
                "max_tokens": 32,
                "messages": [
                    {"role": "user", "content": "hi"},
                    {"role": "assistant", "function_call": {"name": long_name, "arguments": "{}"}},
                    {"role": "function", "name": long_name, "content": "ok"}
                ],
                "functions": [{"name": long_name, "parameters": {"type": "object"}}],
                "function_call": {"name": long_name}
            }),
        );
        for path in [
            "/functions/0/name",
            "/messages/1/function_call/name",
            "/function_call/name",
        ] {
            assert!(
                losses.iter().any(|loss| loss.path == path),
                "missing {path}: {}",
                describe_losses(&losses)
            );
        }
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.contains("/function/name")
                    || loss.path.starts_with("/tool_choice")),
            "{}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn deprecated_generate_summary_loss_uses_its_source_path() {
    let (_, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "reasoning": {"generate_summary": "auto"}
        }),
    );
    assert!(
        has_loss(&losses, "/reasoning/generate_summary", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/reasoning/summary"),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_stream_error_fields_are_reported_for_responses() {
    let stream = concat!(
        "data: {\"error\":{\"message\":\"bad\",\"type\":\"invalid_request_error\",\"param\":null,\"code\":\"invalid_value\",\"misalignment\":{\"category\":\"policy\"}},\"request_id\":\"req_1\"}\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    for path in ["/request_id", "/error/misalignment", "/error/type"] {
        assert!(
            has_loss(&losses, path, LossKind::Dropped),
            "{path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn exact_temperature_and_top_p_are_preserved() {
    let source: Value = serde_json::from_str(
        r#"{"model":"m","messages":[{"role":"user","content":"hi"}],
            "temperature":1e-400,"top_p":0.999999999999999999999999999}"#,
    )
    .expect("source json");
    let (body, losses) = convert_input(OPENAI, RESPONSES, &source);
    assert_eq!(
        body["temperature"].to_string(),
        source["temperature"].to_string()
    );
    assert_eq!(body["top_p"].to_string(), source["top_p"].to_string());
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn instruction_item_without_role_has_resolving_losses() {
    let (_, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "instructions": [{"type": "input_text", "text": "sys part"}],
            "input": "hi"
        }),
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/instructions/0/role"),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        has_loss(&losses, "/instructions/0", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn logprob_missing_bytes_loss_points_at_the_entry() {
    let (_, losses) = convert_output(
        OPENAI,
        RESPONSES,
        &json!({
            "id": "c1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hi"},
                "finish_reason": "stop",
                "logprobs": {"content": [
                    {"token": "Hi", "logprob": -0.2, "top_logprobs": []}
                ], "refusal": null}
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }),
    );
    assert!(
        has_loss(
            &losses,
            "/choices/0/logprobs/content/0",
            LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn stream_identity_drift_is_reported_for_responses() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m1\",\"service_tier\":\"priority\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"a\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m2\",\"service_tier\":\"flex\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"b\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    for path in ["/id", "/model", "/service_tier"] {
        assert!(
            has_loss(&losses, path, LossKind::Approximated),
            "{path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn synthesized_schema_additional_properties_loss_is_synthesized() {
    let (body, losses) = convert_input(
        RESPONSES,
        ANTHROPIC,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{"type": "function", "name": "f", "strict": true}]
        }),
    );
    assert_eq!(
        body["tools"][0]["input_schema"]["additionalProperties"],
        false
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/tools/0/parameters" && loss.kind == LossKind::Synthesized),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/tools/0/parameters" && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn legacy_function_call_argument_loss_path_resolves() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "assistant", "content": null,
                 "function_call": {"name": "lookup", "arguments": "not json"}},
                {"role": "function", "name": "lookup", "content": "ok"}
            ]
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/messages/0/function_call/arguments"
                && loss.kind == LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.contains("/function_call/function/")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn namespace_name_collisions_drop_duplicates_with_a_loss() {
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [
                {"type": "namespace", "name": "ns", "description": "NS",
                 "tools": [{"type": "function", "name": "f", "parameters": {"type": "object"}}]},
                {"type": "function", "name": "ns__f", "parameters": {"type": "object"}}
            ]
        }),
    );
    let tools = chat["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 1, "{chat}");
    assert_eq!(tools[0]["function"]["name"], "ns__f");
    assert!(
        has_loss(&losses, "/tools/1", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_text_events_omit_logprob_bytes() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"h\"},\"logprobs\":{\"content\":[{\"token\":\"h\",\"logprob\":-0.5,\"bytes\":[104],\"top_logprobs\":[]}],\"refusal\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\",\"logprobs\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, stream, &options());
    let frames = stream_data(&output);
    for kind in ["response.output_text.delta", "response.output_text.done"] {
        let frame = frames
            .iter()
            .find(|frame| frame["type"] == kind)
            .expect(kind);
        assert!(
            frame["logprobs"][0].get("bytes").is_none(),
            "{kind}: {frame}"
        );
    }
    let part = frames
        .iter()
        .find(|frame| frame["type"] == "response.content_part.done")
        .expect("content part done");
    assert_eq!(part["part"]["logprobs"][0]["bytes"], json!([104]));
}

// ---------------------------------------------------------------------------
// Final regressions
// ---------------------------------------------------------------------------

#[test]
fn streamed_namespace_tool_names_are_qualified() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":null}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc\",\"call_id\":\"c1\",\"name\":\"get\",\"namespace\":\"crm\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc\",\"output_index\":0,\"delta\":\"{}\"}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc\",\"call_id\":\"c1\",\"name\":\"get\",\"namespace\":\"crm\",\"arguments\":\"{}\",\"status\":\"completed\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"function_call\",\"id\":\"fc\",\"call_id\":\"c1\",\"name\":\"get\",\"namespace\":\"crm\",\"arguments\":\"{}\",\"status\":\"completed\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    for target in [OPENAI, ANTHROPIC] {
        let (output, losses) = convert_stream(RESPONSES, target, stream, &options());
        assert!(output.contains("crm__get"), "{target}: {output}");
        assert!(
            !losses
                .iter()
                .any(|loss| loss.path.ends_with("/namespace") && loss.kind == LossKind::Dropped),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn allowed_tools_namespace_references_are_qualified() {
    let (chat, _) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "namespace", "name": "crm", "description": "CRM",
                "tools": [{"type": "function", "name": "get", "parameters": {"type": "object"}}]
            }],
            "tool_choice": {
                "type": "allowed_tools",
                "mode": "auto",
                "tools": [{"type": "function", "name": "get"}]
            }
        }),
    );
    assert_eq!(
        chat["tool_choice"]["allowed_tools"]["tools"][0]["function"]["name"],
        "crm__get"
    );
}

#[test]
fn web_search_user_location_defaults_type_for_chat() {
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search",
                "user_location": {"city": "Paris"}
            }]
        }),
    );
    assert_eq!(
        chat["web_search_options"]["user_location"]["type"],
        "approximate"
    );
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn web_search_preview_maps_to_chat_options() {
    let (chat, losses) = convert_input(
        RESPONSES,
        OPENAI,
        &json!({
            "model": "m",
            "input": "hi",
            "tools": [{
                "type": "web_search_preview",
                "search_context_size": "low",
                "search_content_types": ["text"],
                "user_location": {"type": "approximate", "city": "Paris"}
            }]
        }),
    );
    assert_eq!(chat["web_search_options"]["search_context_size"], "low");
    assert!(
        has_loss(&losses, "/tools/0/search_content_types", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_stream_diagnostics_map_to_responses() {
    let stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"diagnostics\":{\"cache_miss_reason\":{\"type\":\"tools_changed\",\"cache_missed_input_tokens\":5}},\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, stream, &options());
    assert!(
        output.contains("\"prompt_cache_diagnostics\":{\"cache_missed_tokens\":5"),
        "{output}"
    );
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path == "/message/diagnostics"),
        "{}",
        describe_losses(&losses)
    );

    let (_, losses) = convert_stream(ANTHROPIC, OPENAI, stream, &options());
    assert!(
        has_loss(&losses, "/message/diagnostics", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn standard_speed_maps_to_default_openai_tier() {
    let response = json!({
        "id": "a",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "text", "text": "hi"}],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1, "speed": "standard"}
    });
    for target in [OPENAI, RESPONSES] {
        let (body, _) = convert_output(ANTHROPIC, target, &response);
        assert_eq!(body["service_tier"], "default", "{target}: {body}");
    }
}

#[test]
fn stream_obfuscation_is_carried_between_openai_protocols() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"obfuscation\":\"abc\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, stream, &options());
    assert!(output.contains("\"obfuscation\":\"abc\""), "{output}");
    assert!(
        !losses.iter().any(|loss| loss.path == "/obfuscation"),
        "{}",
        describe_losses(&losses)
    );

    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"obfuscation\":\"xyz\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":null}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\",\"annotations\":[],\"logprobs\":[]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(output.contains("\"obfuscation\":\"xyz\""), "{output}");

    let (_, losses) = convert_stream(RESPONSES, ANTHROPIC, stream, &options());
    assert!(
        has_loss(&losses, "/obfuscation", LossKind::Dropped),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn mixed_type_enum_expands_to_any_of_for_strict_mode() {
    let (body, losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &json!({
            "model": "m",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}],
            "output_config": {"format": {"type": "json_schema", "schema": {
                "type": "object",
                "properties": {"mode": {"enum": ["auto", null]}},
                "required": ["mode"],
                "additionalProperties": false
            }}}
        }),
    );
    let schema = &body["response_format"]["json_schema"]["schema"]["properties"]["mode"];
    let branches = schema["anyOf"].as_array().expect("anyOf");
    assert_eq!(branches.len(), 2, "{schema}");
    assert!(branches.iter().any(|branch| branch["type"] == "string"));
    assert!(branches.iter().any(|branch| branch["type"] == "null"));
    assert!(schema.get("type").is_none(), "{schema}");
    assert!(
        has_loss(
            &losses,
            "/output_config/format/schema/properties/mode/enum",
            LossKind::Approximated
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_stream_uses_first_choice_when_zero_is_absent() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":1,\"delta\":{\"content\":\"B\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":1,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    for target in [RESPONSES, ANTHROPIC] {
        let (output, losses) = convert_stream(OPENAI, target, stream, &options());
        assert!(output.contains('B'), "{target}: {output}");
        assert!(!output.contains("stream_truncated"), "{target}: {output}");
        assert!(
            has_loss(&losses, "/choices/0/index", LossKind::Approximated),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn anthropic_missing_message_stop_completes_chat_stream() {
    let stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, OPENAI, stream, &options());
    assert!(output.contains("\"finish_reason\":\"stop\""), "{output}");
    assert!(output.contains("[DONE]"), "{output}");
    assert!(!output.contains("stream_truncated"), "{output}");
    assert!(
        has_loss(&losses, "/message_stop", LossKind::Synthesized),
        "{}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Final property regressions
// ---------------------------------------------------------------------------

#[test]
fn legacy_tool_ids_do_not_collide_with_source_ids() {
    let (anthropic, _) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": null,
                 "function_call": {"name": "legacy", "arguments": "{}"}},
                {"role": "function", "name": "legacy", "content": "legacy-result"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "call_legacy_1", "type": "function",
                     "function": {"name": "other", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "call_legacy_1", "content": "other"}
            ]
        }),
    );
    let mut ids = Vec::new();
    for message in anthropic["messages"].as_array().expect("messages") {
        for block in message["content"].as_array().expect("content") {
            if block["type"] == "tool_use" {
                ids.push(block["id"].as_str().unwrap_or_default().to_owned());
            }
        }
    }
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!(ids.len(), 2, "{anthropic}");
    assert_eq!(unique.len(), ids.len(), "duplicate tool ids: {ids:?}");
}

#[test]
fn conflicting_chat_stream_finish_reasons_are_reported() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"b\"},\"finish_reason\":\"length\"}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    for target in [RESPONSES, ANTHROPIC] {
        let (_, losses) = convert_stream(OPENAI, target, stream, &options());
        assert!(
            has_loss(&losses, "/choices/0/finish_reason", LossKind::Approximated),
            "{target}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn empty_stream_tool_arguments_report_synthesis_for_anthropic() {
    let stream = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, stream, &options());
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized && loss.path.contains("arguments")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_stream_error_without_type_reports_approximation() {
    let stream = concat!(
        "event: error\ndata: {\"type\":\"error\",\"code\":\"invalid_value\",\"message\":\"bad\",\"param\":\"temperature\",\"sequence_number\":0}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(
        has_loss(&losses, "/code", LossKind::Approximated),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn snapshot_only_logprob_bytes_are_reported_for_chat() {
    let stream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":null}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"h\",\"logprobs\":[{\"token\":\"h\",\"logprob\":-0.5,\"top_logprobs\":[]}]}\n\n",
        "event: response.output_text.done\ndata: {\"type\":\"response.output_text.done\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"text\":\"h\",\"logprobs\":[{\"token\":\"h\",\"logprob\":-0.5,\"top_logprobs\":[]}]}\n\n",
        "event: response.content_part.done\ndata: {\"type\":\"response.content_part.done\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"h\",\"annotations\":[],\"logprobs\":[{\"token\":\"h\",\"logprob\":-0.5,\"bytes\":[104],\"top_logprobs\":[]}]}}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"h\",\"annotations\":[],\"logprobs\":[{\"token\":\"h\",\"logprob\":-0.5,\"bytes\":[104],\"top_logprobs\":[]}]}]}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"h\",\"annotations\":[],\"logprobs\":[{\"token\":\"h\",\"logprob\":-0.5,\"bytes\":[104],\"top_logprobs\":[]}]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"
    );
    let (_, losses) = convert_stream(RESPONSES, OPENAI, stream, &options());
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path.ends_with("/logprobs")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn all_of_branch_loss_paths_resolve_in_the_source() {
    let (_, losses) = convert_input(
        OPENAI,
        ANTHROPIC,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "o", "schema": {
                    "allOf": [
                        {"type": "object"},
                        {"anyOf": [{"type": "object"}, {"type": "object"}]}
                    ]
                }}
            }
        }),
    );
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.ends_with("/allOf/1/anyOf")),
        "{}",
        describe_losses(&losses)
    );
}
