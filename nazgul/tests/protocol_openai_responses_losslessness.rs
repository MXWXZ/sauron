//! Offline regression cases for the OpenAI Responses API.
//!
//! These tests encode official-schema expectations for fields shared by the
//! OpenAI Chat Completions and Responses protocols.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

// ---------------------------------------------------------------------------
// Stream termination
// ---------------------------------------------------------------------------

/// A complete Anthropic stream ends with `message_stop`; that event is the
/// terminal marker, so the converter must not also report that the stream ended
/// without one.
#[test]
fn anthropic_complete_stream_does_not_report_missing_message_stop() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);
    let terminals = parse_sse(&output)
        .iter()
        .filter(|frame| {
            let data: Value = serde_json::from_str(&frame.data).unwrap_or_default();
            matches!(
                data["type"].as_str(),
                Some("response.completed" | "response.incomplete" | "response.failed")
            )
        })
        .count();
    assert_eq!(
        terminals, 1,
        "a Responses stream must contain exactly one terminal event"
    );
    expect_no_losses(&losses, &["/message_stop"]);
}

/// Anthropic streams send tool arguments as several `input_json_delta` events.
/// Every delta belongs to the same arguments buffer; only the first one may be
/// treated as pre-filled input.
#[test]
fn anthropic_tool_argument_deltas_are_all_forwarded() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"1}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);

    let mut deltas = String::new();
    let mut done_arguments = None;
    let mut completed_arguments = None;
    for frame in parse_sse(&output) {
        let data: Value = serde_json::from_str(&frame.data).expect("JSON SSE data");
        match data["type"].as_str() {
            Some("response.function_call_arguments.delta") => {
                deltas.push_str(data["delta"].as_str().expect("delta"));
            }
            Some("response.function_call_arguments.done") => {
                done_arguments = data["arguments"].as_str().map(str::to_owned);
            }
            Some("response.completed") => {
                completed_arguments = data["response"]["output"]
                    .as_array()
                    .and_then(|items| items.iter().find(|item| item["type"] == "function_call"))
                    .and_then(|item| item["arguments"].as_str())
                    .map(str::to_owned);
            }
            _ => {}
        }
    }
    assert_eq!(deltas, r#"{"x":1}"#);
    assert_eq!(done_arguments.as_deref(), Some(r#"{"x":1}"#));
    assert_eq!(completed_arguments.as_deref(), Some(r#"{"x":1}"#));
    expect_no_losses(&losses, &["/delta/partial_json"]);
}

// ---------------------------------------------------------------------------
// Structured output strictness
// ---------------------------------------------------------------------------

/// `strict` defaults to `false` in both OpenAI protocols. An explicit `false`
/// from Responses must stay `false` when moved to Chat Completions.
#[test]
fn responses_explicit_non_strict_json_schema_stays_non_strict_for_chat() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "text": {
            "format": {
                "type": "json_schema",
                "name": "out",
                "strict": false,
                "schema": {"type": "object"}
            }
        }
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_eq!(
        chat["response_format"]["json_schema"]["strict"], false,
        "explicit Responses strict=false must not become Chat strict=true"
    );
    expect_no_losses(&losses, &["/text/format/strict"]);
}

/// Omitting `strict` in either OpenAI protocol means non-strict. The default is
/// therefore directly representable and is not a loss.
#[test]
fn responses_default_json_schema_strictness_is_lossless_for_chat() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "text": {
            "format": {
                "type": "json_schema",
                "name": "out",
                "schema": {"type": "object"}
            }
        }
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_eq!(chat["response_format"]["json_schema"]["strict"], false);
    expect_no_losses(&losses, &["/text/format/strict"]);
}

// ---------------------------------------------------------------------------
// Service tier
// ---------------------------------------------------------------------------

fn assert_chat_service_tier(value: &Value) {
    let valid = value.as_str().is_none_or(|tier| {
        matches!(
            tier,
            "auto" | "default" | "flex" | "scale" | "priority" | "fast"
        )
    });
    assert!(
        valid,
        "`ultrafast` is a Responses-only service tier; Chat emitted {value}"
    );
}

#[test]
fn responses_ultrafast_service_tier_is_not_emitted_to_chat_requests() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "service_tier": "ultrafast"
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_chat_service_tier(&chat["service_tier"]);
    expect_losses(&losses, &[("/service_tier", LossKind::Approximated)]);
    expect_no_losses(&losses, &["/speed"]);
}

#[test]
fn responses_priority_service_tier_to_chat_has_no_false_speed_loss() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "service_tier": "priority"
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_eq!(chat["service_tier"], "priority");
    expect_no_losses(&losses, &["/speed"]);
}

#[test]
fn responses_ultrafast_service_tier_is_not_emitted_to_chat_responses() {
    let response = json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 1,
        "status": "completed",
        "model": "m",
        "output": [],
        "usage": null,
        "service_tier": "ultrafast"
    });
    let (chat, losses) = convert_output(RESPONSES, OPENAI, &response);
    assert_chat_service_tier(&chat["service_tier"]);
    expect_losses(&losses, &[("/service_tier", LossKind::Approximated)]);
}

// ---------------------------------------------------------------------------
// store default
// ---------------------------------------------------------------------------

#[test]
fn chat_default_store_does_not_enable_responses_storage() {
    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(
        responses["store"], false,
        "Chat defaults to store=false; Responses defaults to store=true"
    );
    expect_no_losses(&losses, &["/store"]);
}

#[test]
fn responses_default_store_does_not_disable_chat_storage() {
    let responses_request = json!({"model": "m", "input": "hi"});
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(
        chat["store"], true,
        "Responses defaults to store=true; Chat defaults to store=false"
    );
    expect_no_losses(&losses, &["/store"]);
}

#[test]
fn anthropic_default_store_does_not_enable_responses_storage() {
    let anthropic_request = json!({
        "model": "m",
        "max_tokens": 32,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let (responses, losses) = convert_input(ANTHROPIC, RESPONSES, &anthropic_request);
    assert_eq!(responses["store"], false);
    expect_no_losses(&losses, &["/store"]);
}

#[test]
fn responses_default_store_is_reported_when_anthropic_cannot_store() {
    let responses_request = json!({"model": "m", "input": "hi"});
    let (_anthropic, losses) = convert_input(RESPONSES, ANTHROPIC, &responses_request);
    expect_losses(&losses, &[("/store", LossKind::Synthesized)]);
}

// ---------------------------------------------------------------------------
// Shared request fields
// ---------------------------------------------------------------------------

#[test]
fn moderation_survives_between_chat_and_responses() {
    let moderation = json!({
        "model": "omni-moderation-latest",
        "policy": {
            "input": {"mode": "block"},
            "output": {"mode": "score"}
        }
    });

    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "moderation": moderation.clone()
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(responses["moderation"], moderation);
    expect_no_losses(&losses, &["/moderation"]);

    let responses_request = json!({
        "model": "m",
        "input": "hi",
        "moderation": moderation.clone()
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(chat["moderation"], moderation);
    expect_no_losses(&losses, &["/moderation"]);
}

#[test]
fn chat_audio_input_is_not_emitted_to_responses() {
    let chat_request = json!({
        "model": "m",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "transcribe"},
                {
                    "type": "input_audio",
                    "input_audio": {"data": "AAAA", "format": "wav"}
                }
            ]
        }]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    let content = responses["input"][0]["content"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !content.iter().any(|part| part["type"] == "input_audio"),
        "Responses message content does not define input_audio; got {content:?}"
    );
    assert!(
        losses.iter().any(|loss| {
            loss.kind == LossKind::Dropped
                && loss.description.to_ascii_lowercase().contains("audio")
        }),
        "dropping Chat audio for Responses must be reported; losses: {}",
        describe_losses(&losses)
    );
}

#[test]
fn explicit_prompt_cache_options_survive_between_chat_and_responses() {
    let options = json!({"mode": "explicit", "ttl": "30m"});

    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "prompt_cache_options": options.clone()
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(responses["prompt_cache_options"], options);
    expect_no_losses(&losses, &["/prompt_cache_options"]);

    let responses_request = json!({
        "model": "m",
        "input": "hi",
        "prompt_cache_options": options.clone()
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(chat["prompt_cache_options"], options);
    expect_no_losses(&losses, &["/prompt_cache_options"]);
}

#[test]
fn responses_implicit_30m_prompt_cache_options_are_not_lossy_for_chat() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "prompt_cache_options": {"ttl": "30m"}
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_eq!(chat["prompt_cache_options"]["ttl"], "30m");
    expect_no_losses(&losses, &["/prompt_cache_options"]);
}

#[test]
fn prompt_cache_retention_survives_from_chat_to_responses() {
    for retention in ["in_memory", "24h"] {
        let request = json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "prompt_cache_retention": retention
        });
        let (responses, losses) = convert_input(OPENAI, RESPONSES, &request);
        assert_eq!(
            responses["prompt_cache_retention"], retention,
            "prompt_cache_retention is shared by Chat and Responses"
        );
        expect_no_losses(&losses, &["/prompt_cache_retention"]);
    }
}

#[test]
fn prompt_cache_retention_survives_from_responses_to_chat() {
    for retention in ["in_memory", "24h"] {
        let request = json!({
            "model": "m",
            "input": "hi",
            "prompt_cache_retention": retention
        });
        let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
        assert_eq!(
            chat["prompt_cache_retention"], retention,
            "prompt_cache_retention is shared by Chat and Responses"
        );
        expect_no_losses(&losses, &["/prompt_cache_retention"]);
    }
}

#[test]
fn allowed_tools_choice_survives_between_chat_and_responses() {
    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "type": "function",
            "function": {"name": "f", "parameters": {"type": "object"}}
        }],
        "tool_choice": {
            "type": "allowed_tools",
            "allowed_tools": {
                "mode": "required",
                "tools": [{"type": "function", "function": {"name": "f"}}]
            }
        }
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(responses["tool_choice"]["type"], "allowed_tools");
    assert_eq!(responses["tool_choice"]["mode"], "required");
    assert_eq!(
        responses["tool_choice"]["tools"],
        json!([{"type": "function", "name": "f"}])
    );
    expect_no_losses(&losses, &["/tool_choice"]);

    let responses_request = json!({
        "model": "m",
        "input": "hi",
        "tools": [{
            "type": "function",
            "name": "f",
            "parameters": {"type": "object"},
            "strict": false
        }],
        "tool_choice": {
            "type": "allowed_tools",
            "mode": "required",
            "tools": [{"type": "function", "name": "f"}]
        }
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(chat["tool_choice"]["type"], "allowed_tools");
    assert_eq!(chat["tool_choice"]["allowed_tools"]["mode"], "required");
    assert_eq!(
        chat["tool_choice"]["allowed_tools"]["tools"],
        json!([{"type": "function", "function": {"name": "f"}}])
    );
    expect_no_losses(&losses, &["/tool_choice"]);
}

#[test]
fn prompt_cache_breakpoint_without_ttl_is_lossless_between_chat_and_responses() {
    let breakpoint = json!({"mode": "explicit"});

    let chat_request = json!({
        "model": "m",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "text",
                "text": "hi",
                "prompt_cache_breakpoint": breakpoint.clone()
            }]
        }]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(
        responses["input"][0]["content"][0]["prompt_cache_breakpoint"],
        breakpoint
    );
    expect_no_losses(&losses, &["/messages/0/content/0/cache_control"]);

    let responses_request = json!({
        "model": "m",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": "hi",
                "prompt_cache_breakpoint": breakpoint.clone()
            }]
        }]
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(
        chat["messages"][0]["content"][0]["prompt_cache_breakpoint"],
        breakpoint
    );
    expect_no_losses(&losses, &["/input/0/content/0/cache_control"]);
}

#[test]
fn custom_tool_grammar_format_survives_between_chat_and_responses() {
    let flat = json!({
        "type": "grammar",
        "definition": "start: /.*/",
        "syntax": "lark"
    });
    let nested = json!({
        "type": "grammar",
        "grammar": {"definition": "start: /.*/", "syntax": "lark"}
    });

    let responses_request = json!({
        "model": "m",
        "input": "hi",
        "tools": [{
            "type": "custom",
            "name": "sqlish",
            "description": "run sql",
            "format": flat
        }]
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(chat["tools"][0]["custom"]["format"], nested);
    expect_no_losses(&losses, &["/tools/0/format"]);

    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "type": "custom",
            "custom": {
                "name": "sqlish",
                "description": "run sql",
                "format": nested
            }
        }]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(responses["tools"][0]["format"], flat);
    expect_no_losses(&losses, &["/tools/0/custom/format"]);
}

// ---------------------------------------------------------------------------
// Function tool definition
// ---------------------------------------------------------------------------

/// `FunctionTool.strict` is required by the Responses schema. Chat's optional
/// `strict` defaults to `false`, so the default can be materialized exactly.
#[test]
fn responses_function_tool_omitted_strict_reports_automatic_selection_loss() {
    let request = json!({
        "model": "m",
        "input": "hi",
        "tools": [{
            "type": "function",
            "name": "f",
            "parameters": {"type": "object"}
        }]
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &request);
    assert_eq!(chat["tools"][0]["function"]["name"], "f");
    assert!(
        losses.iter().any(|loss| {
            loss.kind == LossKind::Approximated
                && loss.description.to_ascii_lowercase().contains("strict")
        }),
        "Responses automatic strict selection differs from Chat's non-strict default; losses: {}",
        describe_losses(&losses)
    );
}

#[test]
fn chat_function_tool_default_strict_is_materialized_for_responses() {
    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "type": "function",
            "function": {
                "name": "f",
                "description": "d",
                "parameters": {"type": "object"}
            }
        }]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(
        responses["tools"][0]["strict"], false,
        "Responses FunctionTool requires an explicit `strict`"
    );
    expect_no_losses(&losses, &["/tools/0/function/strict"]);
}

#[test]
fn anthropic_function_tool_default_strict_is_materialized_for_responses() {
    let anthropic_request = json!({
        "model": "m",
        "max_tokens": 32,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "name": "f",
            "description": "d",
            "input_schema": {"type": "object"}
        }]
    });
    let (responses, _losses) = convert_input(ANTHROPIC, RESPONSES, &anthropic_request);
    assert_eq!(
        responses["tools"][0]["strict"], false,
        "Responses FunctionTool requires an explicit `strict`"
    );
}

#[test]
fn chat_legacy_function_call_stream_is_converted() {
    let body = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\",\"function_call\":{\"name\":\"legacy\",\"arguments\":\"{\\\"x\\\":1}\"}},\"logprobs\":null,\"finish_reason\":null}],\"usage\":null}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"logprobs\":null,\"finish_reason\":\"function_call\"}],\"usage\":null}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _losses) = convert_stream(OPENAI, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);
    let mut call = None;
    for frame in parse_sse(&output) {
        let data: Value = serde_json::from_str(&frame.data).expect("JSON SSE data");
        if data["type"] == "response.completed" {
            call = data["response"]["output"]
                .as_array()
                .and_then(|items| items.iter().find(|item| item["type"] == "function_call"))
                .cloned();
        }
    }
    let call =
        call.expect("legacy streamed function_call must become a Responses function_call item");
    assert_eq!(call["name"], "legacy");
    assert_eq!(call["arguments"], r#"{"x":1}"#);
    assert!(
        call["call_id"].as_str().is_some_and(|id| !id.is_empty()),
        "Responses function_call requires a call_id"
    );
}

#[test]
fn responses_reasoning_stream_to_chat_reports_nonstandard_field_loss() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"in_progress\",\"model\":\"m\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"status\":\"in_progress\",\"summary\":[],\"content\":[]},\"sequence_number\":1}\n\n",
        "event: response.reasoning_text.delta\ndata: {\"type\":\"response.reasoning_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"think\",\"sequence_number\":2}\n\n",
        "event: response.reasoning_text.done\ndata: {\"type\":\"response.reasoning_text.done\",\"item_id\":\"rs_1\",\"output_index\":0,\"content_index\":0,\"text\":\"think\",\"sequence_number\":3}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"status\":\"completed\",\"summary\":[],\"content\":[{\"type\":\"reasoning_text\",\"text\":\"think\"}]},\"sequence_number\":4}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"object\":\"response\",\"created_at\":1,\"status\":\"completed\",\"model\":\"m\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":5}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, body, &options());
    assert!(
        output.contains("reasoning_content"),
        "default thinking mapping uses the non-standard reasoning_content field"
    );
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Approximated
            && loss.description.contains("reasoning_content")),
        "using the non-standard reasoning_content field must be reported as an approximation; losses: {}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_summary_only_reasoning_reports_summary_loss() {
    let response = json!({
        "id": "r",
        "object": "response",
        "created_at": 1,
        "status": "completed",
        "model": "m",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_1",
                "summary": [{"type": "summary_text", "text": "summary"}],
                "content": []
            },
            {
                "type": "message",
                "id": "msg_1",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "hi",
                    "annotations": [],
                    "logprobs": []
                }]
            }
        ],
        "usage": null
    });
    let (_anthropic, losses) = convert_output(RESPONSES, ANTHROPIC, &response);
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("summary")),
        "a reasoning summary is not raw reasoning text and must be reported as approximate; losses: {}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_stream_service_tier_and_stop_sequence_are_preserved_or_reported() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0,\"service_tier\":\"standard\"}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"stop_sequence\",\"stop_sequence\":\"STOP\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);
    let completed = parse_sse(&output)
        .into_iter()
        .filter_map(|frame| serde_json::from_str::<Value>(&frame.data).ok())
        .rfind(|data| data["type"] == "response.completed")
        .expect("response.completed");
    assert_eq!(
        completed["response"]["service_tier"], "default",
        "Anthropic service_tier standard maps to Responses default"
    );
    expect_losses(
        &losses,
        &[
            ("/delta/stop_reason", LossKind::Approximated),
            ("/delta/stop_sequence", LossKind::Dropped),
        ],
    );
}

#[test]
fn anthropic_thinking_signature_at_block_start_uses_its_source_path() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"why\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (_, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    expect_losses(
        &losses,
        &[("/content_block/signature", LossKind::Approximated)],
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/delta/signature"),
        "signature came from content_block_start"
    );
}

#[test]
fn responses_completed_at_and_instructions_losses_are_reported() {
    let response = json!({
        "id": "r",
        "object": "response",
        "created_at": 1,
        "completed_at": 2,
        "status": "completed",
        "model": "m",
        "instructions": "Be terse.",
        "output": [{
            "type": "message",
            "id": "msg_1",
            "status": "completed",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": "hi",
                "annotations": [],
                "logprobs": []
            }]
        }],
        "usage": null
    });
    let (_chat, losses) = convert_output(RESPONSES, OPENAI, &response);
    expect_losses(
        &losses,
        &[
            ("/completed_at", LossKind::Dropped),
            ("/instructions", LossKind::Dropped),
        ],
    );
}

#[test]
fn documented_responses_metadata_fields_are_reported_when_dropped() {
    let response = json!({
        "id": "r",
        "object": "response",
        "created_at": 1,
        "completed_at": 2,
        "status": "completed",
        "background": true,
        "conversation": {"id": "conv_1"},
        "previous_response_id": "resp_0",
        "model": "m",
        "output": [{
            "type": "message",
            "id": "msg_1",
            "status": "completed",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": "hi",
                "annotations": [],
                "logprobs": []
            }]
        }],
        "prompt_cache_options": {"mode": "implicit", "ttl": "30m"},
        "prompt_cache_diagnostics": {
            "type": "cache_miss",
            "reason": "input_changed",
            "cache_missed_tokens": 5
        },
        "input_transformations": [{
            "type": "reasoning",
            "id": "rs_0",
            "action": "removed",
            "reason": "turn_boundary"
        }],
        "tool_usage": {
            "image_gen": {
                "input_tokens": 1,
                "total_tokens": 2,
                "output_tokens": 1,
                "input_tokens_details": {"text_tokens": 1, "image_tokens": 0}
            },
            "web_search": {"num_requests": 1}
        },
        "usage": {
            "input_tokens": 1,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
            "output_tokens": 1,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 2
        }
    });
    let (_chat, losses) = convert_output(RESPONSES, OPENAI, &response);
    expect_losses(
        &losses,
        &[
            ("/completed_at", LossKind::Dropped),
            ("/background", LossKind::Dropped),
            ("/conversation", LossKind::Dropped),
            ("/previous_response_id", LossKind::Dropped),
            ("/prompt_cache_options", LossKind::Dropped),
            ("/prompt_cache_diagnostics", LossKind::Dropped),
            ("/input_transformations", LossKind::Dropped),
            ("/tool_usage/image_gen", LossKind::Dropped),
            ("/tool_usage/web_search/num_requests", LossKind::Dropped),
        ],
    );
}

#[test]
fn strict_mode_accepts_default_null_responses_fields() {
    let response = json!({
        "id": "r",
        "object": "response",
        "created_at": 1,
        "completed_at": null,
        "status": "completed",
        "error": null,
        "incomplete_details": null,
        "instructions": null,
        "max_output_tokens": null,
        "max_tool_calls": null,
        "model": "m",
        "output": [{
            "type": "message",
            "id": "msg_1",
            "status": "completed",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": "hi",
                "annotations": [],
                "logprobs": []
            }]
        }],
        "parallel_tool_calls": true,
        "prompt_cache_key": null,
        "prompt_cache_retention": null,
        "reasoning": {"effort": null, "summary": null},
        "safety_identifier": null,
        "service_tier": "default",
        "store": false,
        "temperature": 1.0,
        "text": {"format": {"type": "text"}, "verbosity": null},
        "tool_choice": "auto",
        "tools": [],
        "top_logprobs": 0,
        "top_p": 1.0,
        "truncation": "disabled",
        "usage": {
            "input_tokens": 1,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
            "output_tokens": 1,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 2
        },
        "user": null,
        "metadata": {},
        "access_programs": null,
        "background": false
    });
    let mut strict = options();
    strict.strict = true;
    let result = nazgul::convert_with_options(
        nazgul::Direction::Output,
        RESPONSES,
        OPENAI,
        &response.to_string(),
        &strict,
    );
    assert!(
        result.is_ok(),
        "null/default optional Responses fields are not information losses: {:?}",
        result.err()
    );
}

#[test]
fn chat_stream_logprobs_are_preserved_or_reported() {
    let logprobs = json!({
        "content": [{
            "token": "hi",
            "logprob": -0.1,
            "bytes": [104, 105],
            "top_logprobs": [{
                "token": "hi",
                "logprob": -0.1,
                "bytes": [104, 105]
            }]
        }],
        "refusal": null
    });
    let body = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "id": "c",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "delta": {"role": "assistant", "content": "hi"},
                "logprobs": logprobs,
                "finish_reason": "stop"
            }],
            "usage": null
        })
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, &body, &options());
    let preserved = parse_sse(&output).iter().any(|frame| {
        let data: Value = serde_json::from_str(&frame.data).unwrap_or_default();
        data["type"] == "response.output_text.delta"
            && data["logprobs"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
    });
    let reported = losses.iter().any(|loss| {
        loss.description.to_ascii_lowercase().contains("logprob")
            && matches!(loss.kind, LossKind::Dropped | LossKind::Approximated)
    });
    assert!(
        preserved || reported,
        "Chat stream logprobs must be preserved or reported; losses: {}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_parallel_tool_stream_to_anthropic_keeps_inputs() {
    let mut body = String::new();
    body.push_str(&event_frame(
        "response.created",
        &json!({
            "type": "response.created",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "in_progress",
                "model": "m",
                "output": [],
                "usage": null,
                "metadata": {}
            },
            "sequence_number": 0
        }),
    ));
    for (output_index, id, call_id, name) in
        [(0, "fc_1", "call_a", "one"), (1, "fc_2", "call_b", "two")]
    {
        body.push_str(&event_frame(
            "response.output_item.added",
            &json!({
                "type": "response.output_item.added",
                "output_index": output_index,
                "item": {
                    "type": "function_call",
                    "id": id,
                    "call_id": call_id,
                    "name": name,
                    "arguments": "",
                    "status": "in_progress"
                },
                "sequence_number": 1 + output_index
            }),
        ));
    }
    for (sequence, output_index, item_id, delta) in [
        (3, 0, "fc_1", "{\"a\":"),
        (4, 1, "fc_2", "{\"b\":"),
        (5, 0, "fc_1", "1}"),
        (6, 1, "fc_2", "2}"),
    ] {
        body.push_str(&event_frame(
            "response.function_call_arguments.delta",
            &json!({
                "type": "response.function_call_arguments.delta",
                "item_id": item_id,
                "output_index": output_index,
                "delta": delta,
                "sequence_number": sequence
            }),
        ));
    }
    for (sequence, output_index, item_id, arguments) in
        [(7, 0, "fc_1", "{\"a\":1}"), (8, 1, "fc_2", "{\"b\":2}")]
    {
        body.push_str(&event_frame(
            "response.function_call_arguments.done",
            &json!({
                "type": "response.function_call_arguments.done",
                "item_id": item_id,
                "output_index": output_index,
                "arguments": arguments,
                "sequence_number": sequence
            }),
        ));
    }
    for (output_index, id, call_id, name, arguments) in [
        (0, "fc_1", "call_a", "one", "{\"a\":1}"),
        (1, "fc_2", "call_b", "two", "{\"b\":2}"),
    ] {
        body.push_str(&event_frame(
            "response.output_item.done",
            &json!({
                "type": "response.output_item.done",
                "output_index": output_index,
                "item": {
                    "type": "function_call",
                    "id": id,
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments,
                    "status": "completed"
                },
                "sequence_number": 9 + output_index
            }),
        ));
    }
    body.push_str(&event_frame(
        "response.completed",
        &json!({
            "type": "response.completed",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "completed",
                "model": "m",
                "output": [],
                "usage": {
                    "input_tokens": 10,
                    "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
                    "output_tokens": 5,
                    "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": 15
                },
                "metadata": {}
            },
            "sequence_number": 11
        }),
    ));

    let (output, _losses) = convert_stream(RESPONSES, ANTHROPIC, &body, &options());
    let stream = validate_anthropic_stream(&output);
    let tools: Vec<&Value> = stream.message["content"]
        .as_array()
        .expect("content")
        .iter()
        .filter(|block| block["type"] == "tool_use")
        .collect();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["id"], "call_a");
    assert_eq!(tools[0]["input"], json!({"a": 1}));
    assert_eq!(tools[1]["id"], "call_b");
    assert_eq!(tools[1]["input"], json!({"b": 2}));
}

#[test]
fn responses_multi_part_stream_to_chat_reports_boundary_loss() {
    let mut body = String::new();
    body.push_str(&event_frame(
        "response.created",
        &json!({
            "type": "response.created",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "in_progress",
                "model": "m",
                "output": [],
                "usage": null,
                "metadata": {}
            },
            "sequence_number": 0
        }),
    ));
    body.push_str(&event_frame(
        "response.output_item.added",
        &json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "status": "in_progress",
                "content": []
            },
            "sequence_number": 1
        }),
    ));
    let mut sequence = 2;
    for (index, text) in [(0, "alpha"), (1, "beta")] {
        body.push_str(&event_frame(
            "response.content_part.added",
            &json!({
                "type": "response.content_part.added",
                "item_id": "msg_1",
                "output_index": 0,
                "content_index": index,
                "part": {
                    "type": "output_text",
                    "text": "",
                    "annotations": [],
                    "logprobs": []
                },
                "sequence_number": sequence
            }),
        ));
        sequence += 1;
        body.push_str(&event_frame(
            "response.output_text.delta",
            &json!({
                "type": "response.output_text.delta",
                "item_id": "msg_1",
                "output_index": 0,
                "content_index": index,
                "delta": text,
                "logprobs": [],
                "sequence_number": sequence
            }),
        ));
        sequence += 1;
        body.push_str(&event_frame(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "item_id": "msg_1",
                "output_index": 0,
                "content_index": index,
                "text": text,
                "logprobs": [],
                "sequence_number": sequence
            }),
        ));
        sequence += 1;
        body.push_str(&event_frame(
            "response.content_part.done",
            &json!({
                "type": "response.content_part.done",
                "item_id": "msg_1",
                "output_index": 0,
                "content_index": index,
                "part": {
                    "type": "output_text",
                    "text": text,
                    "annotations": [],
                    "logprobs": []
                },
                "sequence_number": sequence
            }),
        ));
        sequence += 1;
    }
    body.push_str(&event_frame(
        "response.output_item.done",
        &json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "status": "completed",
                "content": [
                    {
                        "type": "output_text",
                        "text": "alpha",
                        "annotations": [],
                        "logprobs": []
                    },
                    {
                        "type": "output_text",
                        "text": "beta",
                        "annotations": [],
                        "logprobs": []
                    }
                ]
            },
            "sequence_number": sequence
        }),
    ));
    sequence += 1;
    body.push_str(&event_frame(
        "response.completed",
        &json!({
            "type": "response.completed",
            "response": {
                "id": "r",
                "object": "response",
                "created_at": 1,
                "status": "completed",
                "model": "m",
                "output": [],
                "usage": null,
                "metadata": {}
            },
            "sequence_number": sequence
        }),
    ));

    let (output, losses) = convert_stream(RESPONSES, OPENAI, &body, &options());
    let stream = validate_openai_stream(&output);
    assert_eq!(
        stream.message["content"], "alphabeta",
        "both text parts reach the Chat target"
    );
    assert!(
        losses.iter().any(|loss| {
            loss.kind == LossKind::Approximated
                && (loss.description.to_ascii_lowercase().contains("concatenat")
                    || loss.description.to_ascii_lowercase().contains("boundar"))
        }),
        "merging Responses content parts into one Chat string must be reported; losses: {}",
        describe_losses(&losses)
    );
}

// ---------------------------------------------------------------------------
// Truncation status
// ---------------------------------------------------------------------------

#[test]
fn truncated_non_stream_responses_have_incomplete_output_items() {
    let chat_response = json!({
        "id": "chatcmpl_1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "The ocean is the"},
            "logprobs": null,
            "finish_reason": "length"
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    let (responses, _losses) = convert_output(OPENAI, RESPONSES, &chat_response);
    assert_eq!(responses["status"], "incomplete");
    assert_eq!(
        responses["output"][0]["status"], "incomplete",
        "truncated output messages must report an incomplete item status"
    );

    let anthropic_response = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [{"type": "text", "text": "The ocean is the"}],
        "stop_reason": "max_tokens",
        "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let (responses, _losses) = convert_output(ANTHROPIC, RESPONSES, &anthropic_response);
    assert_eq!(responses["status"], "incomplete");
    assert_eq!(
        responses["output"][0]["status"], "incomplete",
        "truncated output messages must report an incomplete item status"
    );
}

#[test]
fn truncated_chat_stream_has_incomplete_output_items() {
    let body = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"The ocean is the\"},\"logprobs\":null,\"finish_reason\":null}],\"usage\":null}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"logprobs\":null,\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _losses) = convert_stream(OPENAI, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);
    let mut item_status = None;
    let mut final_item_status = None;
    for frame in parse_sse(&output) {
        let data: Value = serde_json::from_str(&frame.data).expect("JSON SSE data");
        match data["type"].as_str() {
            Some("response.output_item.done") => {
                item_status = data["item"]["status"].as_str().map(str::to_owned);
            }
            Some("response.incomplete") => {
                final_item_status = data["response"]["output"][0]["status"]
                    .as_str()
                    .map(str::to_owned);
            }
            _ => {}
        }
    }
    assert_eq!(item_status.as_deref(), Some("incomplete"));
    assert_eq!(final_item_status.as_deref(), Some("incomplete"));
}

#[test]
fn truncated_anthropic_stream_has_incomplete_output_items() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"The ocean is the\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    support::responses::validate_responses_stream(&output);
    let mut item_status = None;
    let mut final_item_status = None;
    for frame in parse_sse(&output) {
        let data: Value = serde_json::from_str(&frame.data).expect("JSON SSE data");
        match data["type"].as_str() {
            Some("response.output_item.done") => {
                item_status = data["item"]["status"].as_str().map(str::to_owned);
            }
            Some("response.incomplete") => {
                final_item_status = data["response"]["output"][0]["status"]
                    .as_str()
                    .map(str::to_owned);
            }
            _ => {}
        }
    }
    assert_eq!(item_status.as_deref(), Some("incomplete"));
    assert_eq!(final_item_status.as_deref(), Some("incomplete"));
}

// ---------------------------------------------------------------------------
// Image detail
// ---------------------------------------------------------------------------

#[test]
fn chat_image_without_detail_gets_required_responses_detail() {
    let chat_request = json!({
        "model": "m",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "what?"},
                {
                    "type": "image_url",
                    "image_url": {"url": "data:image/png;base64,AAAA"}
                }
            ]
        }]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(
        responses["input"][0]["content"][1]["detail"], "auto",
        "Responses input_image requires `detail`; Chat defaults it to auto"
    );
    expect_no_losses(&losses, &["/messages/0/content/1/image_url/detail"]);
}

#[test]
fn anthropic_image_gets_required_responses_detail() {
    let anthropic_request = json!({
        "model": "m",
        "max_tokens": 32,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "what?"},
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": "AAAA"
                    }
                }
            ]
        }]
    });
    let (responses, _losses) = convert_input(ANTHROPIC, RESPONSES, &anthropic_request);
    assert_eq!(
        responses["input"][0]["content"][1]["detail"], "auto",
        "Responses input_image requires `detail`; Anthropic images have no detail"
    );
}

#[test]
fn responses_input_file_conflict_reports_only_unused_sources() {
    let request = json!({
        "model": "m",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [
                {
                    "type": "input_file",
                    "file_id": "file-123",
                    "file_url": "https://example.com/a.pdf",
                    "filename": "a.pdf"
                },
                {"type": "input_text", "text": "summarize"}
            ]
        }]
    });
    let (anthropic, losses) = convert_input(RESPONSES, ANTHROPIC, &request);
    assert_eq!(
        anthropic["messages"][0]["content"][0]["source"]["file_id"], "file-123",
        "the selected file source is preserved"
    );
    expect_no_losses(&losses, &["/input/0/content/0/file_id"]);
    expect_losses(
        &losses,
        &[("/input/0/content/0/file_url", LossKind::Dropped)],
    );
}

// ---------------------------------------------------------------------------
// Shared response fields
// ---------------------------------------------------------------------------

#[test]
fn response_metadata_survives_between_chat_and_responses() {
    let metadata = json!({"trace_id": "abc123", "tenant": "acme"});

    let chat_response = json!({
        "id": "chatcmpl_1",
        "object": "chat.completion",
        "created": 1,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "hi"},
            "finish_reason": "stop"
        }],
        "metadata": metadata.clone(),
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    });
    let (responses, losses) = convert_output(OPENAI, RESPONSES, &chat_response);
    assert_eq!(responses["metadata"], metadata);
    expect_no_losses(&losses, &["/metadata"]);

    let responses_response = json!({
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
            "content": [{
                "type": "output_text",
                "text": "hi",
                "annotations": [],
                "logprobs": []
            }]
        }],
        "metadata": metadata.clone(),
        "usage": null
    });
    let (chat, losses) = convert_output(RESPONSES, OPENAI, &responses_response);
    assert_eq!(chat["metadata"], metadata);
    expect_no_losses(&losses, &["/metadata"]);
}

#[test]
fn prompt_cache_options_and_retention_are_independent() {
    let options = json!({"mode": "explicit", "ttl": "30m"});

    let chat_request = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "prompt_cache_options": options.clone(),
        "prompt_cache_retention": "24h"
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(responses["prompt_cache_options"], options);
    assert_eq!(responses["prompt_cache_retention"], "24h");
    expect_no_losses(
        &losses,
        &["/prompt_cache_options", "/prompt_cache_retention"],
    );

    let responses_request = json!({
        "model": "m",
        "input": "hi",
        "prompt_cache_options": options.clone(),
        "prompt_cache_retention": "24h"
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(chat["prompt_cache_options"], options);
    assert_eq!(chat["prompt_cache_retention"], "24h");
    expect_no_losses(
        &losses,
        &["/prompt_cache_options", "/prompt_cache_retention"],
    );
}

// ---------------------------------------------------------------------------
// Developer role
// ---------------------------------------------------------------------------

#[test]
fn chat_developer_role_stays_developer_in_responses() {
    let chat_request = json!({
        "model": "m",
        "messages": [
            {"role": "developer", "content": "Be terse."},
            {"role": "user", "content": "Hi"}
        ]
    });
    let (responses, losses) = convert_input(OPENAI, RESPONSES, &chat_request);
    assert_eq!(
        responses["input"][0]["role"], "developer",
        "Responses supports the developer role natively"
    );
    expect_no_losses(&losses, &["/messages/0/role"]);
}

#[test]
fn responses_developer_role_stays_developer_in_chat() {
    let responses_request = json!({
        "model": "m",
        "input": [
            {
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": "Be terse."}]
            },
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "Hi"}]
            }
        ]
    });
    let (chat, losses) = convert_input(RESPONSES, OPENAI, &responses_request);
    assert_eq!(
        chat["messages"][0]["role"], "developer",
        "Chat Completions supports the developer role natively"
    );
    expect_no_losses(&losses, &["/input/0/role"]);
}
