//! Anthropic Messages response → OpenAI Chat Completion response conformance.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn convert(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_output(ANTHROPIC, OPENAI, body);
    validate_openai_completion(&value);
    (value, losses)
}

use support::anthropic_message as message;

#[test]
fn text_response_maps_to_a_chat_completion() {
    let (body, losses) = convert(&message(
        json!([{"type": "text", "text": "answer"}]),
        "end_turn",
        json!({}),
    ));
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["id"], "msg_1");
    assert_eq!(body["model"], "claude-x");
    assert_eq!(
        body["created"], 0,
        "deterministic timestamp policy by default"
    );
    assert_eq!(
        body["choices"],
        json!([{
            "index": 0,
            "message": {"role": "assistant", "content": "answer"},
            "logprobs": null,
            "finish_reason": "stop"
        }])
    );
    assert_eq!(
        body["usage"],
        json!({
            "prompt_tokens": 10,
            "completion_tokens": 5,
            "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0}
        })
    );
    assert_eq!(body["service_tier"], "default");
    expect_losses(&losses, &[("/created", LossKind::Synthesized)]);
}

#[test]
fn thinking_blocks_become_reasoning_content() {
    let (body, losses) = convert(&message(
        json!([
            {"type": "thinking", "thinking": "reason", "signature": "sig=="},
            {"type": "text", "text": "answer"}
        ]),
        "end_turn",
        json!({}),
    ));
    assert_eq!(body["choices"][0]["message"]["reasoning_content"], "reason");
    assert_eq!(body["choices"][0]["message"]["content"], "answer");
    expect_losses(&losses, &[("/content/0/signature", LossKind::Dropped)]);
}

#[test]
fn thinking_field_is_configurable() {
    let response = message(
        json!([{"type": "thinking", "thinking": "reason", "signature": "sig=="}, {"type": "text", "text": "a"}]),
        "end_turn",
        json!({}),
    );
    for (field_option, field, standard) in [
        (
            nazgul::ThinkingField::ReasoningContent,
            "reasoning_content",
            true,
        ),
        (nazgul::ThinkingField::Reasoning, "reasoning", true),
        (
            nazgul::ThinkingField::Custom("thoughts".into()),
            "thoughts",
            false,
        ),
    ] {
        let (value, _losses) = convert_output_with(
            ANTHROPIC,
            OPENAI,
            &response,
            &options_with(field_option, false),
        );
        if standard {
            validate_openai_completion(&value);
        } else {
            // A caller-chosen extension field is outside the standard schema.
            assert_eq!(value["object"], "chat.completion");
            assert_eq!(value["choices"][0]["message"]["role"], "assistant");
        }
        assert_eq!(value["choices"][0]["message"][field], "reason");
    }

    let (value, losses) = convert_output_with(
        ANTHROPIC,
        OPENAI,
        &response,
        &options_with(nazgul::ThinkingField::Drop, false),
    );
    validate_openai_completion(&value);
    assert!(
        !value["choices"][0]["message"]
            .as_object()
            .unwrap()
            .contains_key("reasoning_content")
    );
    expect_loss_kind(&losses, LossKind::Dropped);
}

#[test]
fn redacted_thinking_has_no_openai_representation() {
    let (_, losses) = convert(&message(
        json!([
            {"type": "redacted_thinking", "data": "opaque"},
            {"type": "text", "text": "a"}
        ]),
        "end_turn",
        json!({}),
    ));
    expect_losses(&losses, &[("/content/0", LossKind::Dropped)]);
}

#[test]
fn tool_use_blocks_become_tool_calls() {
    let (body, losses) = convert(&message(
        json!([
            {"type": "text", "text": "checking"},
            {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF", "units": "c"}},
            {"type": "tool_use", "id": "toolu_2", "name": "noop", "input": {}}
        ]),
        "tool_use",
        json!({}),
    ));
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        body["choices"][0]["message"]["tool_calls"],
        json!([
            {"id": "toolu_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\",\"units\":\"c\"}"}},
            {"id": "toolu_2", "type": "function", "function": {"name": "noop", "arguments": "{}"}}
        ])
    );
    expect_losses(&losses, &[("/created", LossKind::Synthesized)]);
}

#[test]
fn server_tool_blocks_are_reported() {
    let (body, losses) = convert(&message(
        json!([
            {"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {"query": "x"}, "caller": {"type": "direct"}},
            {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": []},
            {"type": "text", "text": "answer"}
        ]),
        "end_turn",
        json!({}),
    ));
    assert_eq!(body["choices"][0]["message"]["content"], "answer");
    expect_losses(
        &losses,
        &[
            ("/content/0", LossKind::Dropped),
            ("/content/1", LossKind::Dropped),
        ],
    );
}

#[test]
fn stop_reason_matrix() {
    for (stop, finish) in [
        ("end_turn", "stop"),
        ("max_tokens", "length"),
        ("stop_sequence", "stop"),
        ("tool_use", "tool_calls"),
        ("pause_turn", "stop"),
        ("refusal", "content_filter"),
        ("model_context_window_exceeded", "length"),
    ] {
        let content = if stop == "tool_use" {
            json!([{"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}])
        } else {
            json!([{"type": "text", "text": "t"}])
        };
        let (body, losses) = convert(&message(content, stop, json!({})));
        assert_eq!(
            body["choices"][0]["finish_reason"], finish,
            "stop_reason {stop}"
        );
        let approximated = losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated && loss.path == "/stop_reason");
        match stop {
            // These stop reasons exist in both protocols.
            "end_turn" | "max_tokens" | "tool_use" => {
                assert!(!approximated, "{stop} is a lossless mapping");
            }
            _ => assert!(
                approximated,
                "{stop} must be reported as approximated: {}",
                describe_losses(&losses)
            ),
        }
    }
}

#[test]
fn unknown_stop_reason_is_reported() {
    let (body, losses) = convert(&message(
        json!([{"type": "text", "text": "t"}]),
        "future_reason",
        json!({}),
    ));
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    expect_loss_kind(&losses, LossKind::Approximated);
    expect_loss_kind(&losses, LossKind::Dropped);
}

#[test]
fn missing_stop_reason_is_synthesized() {
    let (body, losses) = convert(&message(
        json!([{"type": "text", "text": "t"}]),
        "end_turn",
        json!({"stop_reason": null}),
    ));
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    expect_loss_for(&losses, "stop_reason", LossKind::Synthesized);
}

#[test]
fn stop_sequence_is_reported() {
    let (body, losses) = convert(&message(
        json!([{"type": "text", "text": "t"}]),
        "stop_sequence",
        json!({"stop_sequence": "END"}),
    ));
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    expect_losses(&losses, &[("/stop_sequence", LossKind::Dropped)]);
}

#[test]
fn multiple_text_blocks_are_joined() {
    let (body, losses) = convert(&message(
        json!([
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"},
            {"type": "text", "text": "c", "citations": [{"type": "char_location", "cited_text": "c", "document_index": 0, "document_title": "d", "start_char_index": 0, "end_char_index": 1}]}
        ]),
        "end_turn",
        json!({}),
    ));
    assert_eq!(body["choices"][0]["message"]["content"], "abc");
    expect_losses(&losses, &[("/content", LossKind::Approximated)]);
    expect_losses(&losses, &[("/content/2/citations", LossKind::Dropped)]);
}

#[test]
fn empty_content_keeps_content_null() {
    let (body, losses) = convert(&message(json!([]), "end_turn", json!({})));
    assert!(body["choices"][0]["message"]["content"].is_null());
    expect_losses(&losses, &[("/created", LossKind::Synthesized)]);
}

#[test]
fn usage_matrix() {
    let (body, losses) = convert(&message(
        json!([{"type": "text", "text": "t"}]),
        "end_turn",
        json!({"usage": {
            "input_tokens": 60,
            "cache_creation_input_tokens": 10,
            "cache_read_input_tokens": 30,
            "output_tokens": 20,
            "service_tier": "priority",
            "cache_creation": {"ephemeral_5m_input_tokens": 4, "ephemeral_1h_input_tokens": 6},
            "output_tokens_details": {"thinking_tokens": 5},
            "server_tool_use": {"web_search_requests": 2, "web_fetch_requests": 1},
            "inference_geo": "global",
            "speed": "standard"
        }}),
    ));
    assert_eq!(
        body["usage"],
        json!({
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "total_tokens": 120,
            "prompt_tokens_details": {"cached_tokens": 30, "cache_write_tokens": 10},
            "completion_tokens_details": {"reasoning_tokens": 5}
        })
    );
    assert_eq!(body["service_tier"], "priority");
    expect_losses(
        &losses,
        &[
            ("/usage/cache_creation", LossKind::Dropped),
            ("/usage/server_tool_use", LossKind::Dropped),
            ("/usage/inference_geo", LossKind::Dropped),
        ],
    );
}

#[test]
fn service_tier_matrix() {
    for (tier, expected, lossy) in [
        ("standard", "default", false),
        ("priority", "priority", false),
        ("batch", "flex", true),
    ] {
        let (body, losses) = convert(&message(
            json!([{"type": "text", "text": "t"}]),
            "end_turn",
            json!({"usage": {
                "input_tokens": 1, "output_tokens": 1,
                "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
                "service_tier": tier
            }}),
        ));
        assert_eq!(body["service_tier"], expected, "service_tier {tier}");
        assert_eq!(
            losses.iter().any(|loss| loss.path == "/usage/service_tier"),
            lossy,
            "service_tier {tier}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn missing_usage_is_synthesized() {
    let (body, losses) = convert(&json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "text", "text": "x"}],
        "stop_reason": "end_turn", "stop_sequence": null
    }));
    // A synthesized usage object is emitted so the loss describes the actual
    // output rather than an omitted field.
    assert_eq!(body["usage"]["prompt_tokens"], 0);
    assert_eq!(body["usage"]["completion_tokens"], 0);
    assert_eq!(body["usage"]["total_tokens"], 0);
    expect_loss_for(&losses, "usage", LossKind::Synthesized);
}

#[test]
fn container_diagnostics_and_stop_details_are_reported() {
    let (_, losses) = convert(&message(
        json!([{"type": "text", "text": ""}]),
        "refusal",
        json!({
            "container": {"id": "c", "expires_at": "2026-01-01T00:00:00Z", "skills": null},
            "diagnostics": {"cache_miss_reason": null},
            "stop_details": {"type": "refusal", "category": "cyber", "explanation": "no"}
        }),
    ));
    for field in ["container", "diagnostics", "stop_details"] {
        expect_losses(
            &losses,
            &[(format!("/{field}").as_str(), LossKind::Dropped)],
        );
    }
}

#[test]
fn created_timestamp_policy_is_configurable() {
    let response = message(
        json!([{"type": "text", "text": "t"}]),
        "end_turn",
        json!({}),
    );
    let options = nazgul::ConversionOptions {
        timestamp: nazgul::TimestampPolicy::Fixed(1234),
        ..nazgul::ConversionOptions::default()
    };
    let (body, _) = convert_output_with(ANTHROPIC, OPENAI, &response, &options);
    assert_eq!(body["created"], 1234);
}

#[test]
fn output_is_json_serialisable_and_has_exactly_one_choice() {
    let (body, _) = convert(&message(
        json!([{"type": "text", "text": "t"}]),
        "end_turn",
        json!({}),
    ));
    let choices = body["choices"].as_array().unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0]["index"], 0);
}

#[test]
fn malformed_response_bodies_are_rejected() {
    let body = json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": "not array",
                      "stop_reason": "end_turn", "stop_sequence": null,
                      "usage": {"input_tokens": 1, "output_tokens": 1}});
    let error = convert_output_error(ANTHROPIC, OPENAI, &body);
    assert!(
        matches!(error, nazgul::Error::InvalidBody { .. }),
        "{error}"
    );
}
