//! Loss reporting contract and lossless round-trip properties.
//!
//! `Loss::path` is documented as the *source* location, so the paths must point
//! into the document that was handed to the converter, not into the intermediate
//! representation or the target document. The round-trip properties check that
//! conversions which report no losses preserve every value.

mod support;

use nazgul::{ConversionOptions, Loss, LossKind};
use serde_json::{Value, json};
use support::*;

/// Source-location expectations for losses emitted by encoders. Each entry is
/// (direction, from, to, source body, expected loss path, kind).
#[test]
fn loss_paths_point_at_source_locations() {
    let mut failures: Vec<String> = Vec::new();
    let mut check = |label: &str, losses: &[Loss], path: &str, kind: LossKind| {
        if !losses
            .iter()
            .any(|loss| loss.path == path && loss.kind == kind)
        {
            failures.push(format!(
                "{label}: expected ({path}, {kind:?}); reported: [{}]",
                losses
                    .iter()
                    .map(|loss| format!("({:?}, {})", loss.kind, loss.path))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };

    // OpenAI → Anthropic request: a user message name after a leading system
    // message. The source index is 1.
    let body = openai_request(
        json!([
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "hi", "name": "bob"}
        ]),
        json!({"max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    check("user name", &losses, "/messages/1/name", LossKind::Dropped);

    // OpenAI → Anthropic request: image `detail`.
    let body = openai_request(
        json!([{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "https://e/a.png", "detail": "low"}}
        ]}]),
        json!({"max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    check(
        "image detail",
        &losses,
        "/messages/0/content/0/image_url/detail",
        LossKind::Dropped,
    );

    // OpenAI → Anthropic request: input audio.
    let body = openai_request(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "listen"},
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
        ]}]),
        json!({"max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    check(
        "input audio",
        &losses,
        "/messages/0/content/1/input_audio",
        LossKind::Dropped,
    );

    // OpenAI → Anthropic request: reasoning content of an assistant turn.
    let body = openai_request(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "answer", "reasoning_content": "thought"}
        ]),
        json!({"max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    check(
        "reasoning content",
        &losses,
        "/messages/1/reasoning_content",
        LossKind::Dropped,
    );

    // Anthropic → OpenAI request: thinking signature and redacted thinking.
    let body = anthropic_request(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "t", "signature": "sig"},
                {"type": "redacted_thinking", "data": "opaque"},
                {"type": "text", "text": "a"}
            ]}
        ]),
        json!({}),
    );
    let (_, losses) = convert_input(ANTHROPIC, OPENAI, &body);
    check(
        "thinking signature",
        &losses,
        "/messages/1/content/0/signature",
        LossKind::Dropped,
    );
    check(
        "redacted thinking",
        &losses,
        "/messages/1/content/1",
        LossKind::Dropped,
    );

    // Anthropic → OpenAI request: the thinking mode has no OpenAI equivalent.
    let body = anthropic_request(
        json!([{"role": "user", "content": "hi"}]),
        json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "high"}}),
    );
    let (_, losses) = convert_input(ANTHROPIC, OPENAI, &body);
    check(
        "thinking mode",
        &losses,
        "/thinking/type",
        LossKind::Dropped,
    );

    // Anthropic → OpenAI request: top-level cache TTL.
    let body = anthropic_request(
        json!([{"role": "user", "content": "hi"}]),
        json!({"cache_control": {"type": "ephemeral", "ttl": "1h"}}),
    );
    let (_, losses) = convert_input(ANTHROPIC, OPENAI, &body);
    check(
        "cache ttl",
        &losses,
        "/cache_control/ttl",
        LossKind::Approximated,
    );

    assert!(
        failures.is_empty(),
        "loss paths are not source locations:\n{}",
        failures.join("\n")
    );
}

#[test]
fn loss_values_are_bounded() {
    let body = openai_request(
        json!([{"role": "user", "content": "hi"}]),
        json!({"future_small": "ok", "future_large": "x".repeat(2000), "max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    let small = losses
        .iter()
        .find(|loss| loss.path == "/future_small")
        .unwrap();
    assert_eq!(small.value, Some(Value::String("ok".into())));
    let large = losses
        .iter()
        .find(|loss| loss.path == "/future_large")
        .unwrap();
    assert_eq!(large.value, None, "large values are not retained in a loss");

    let big_array = Value::Array((0..40).map(|index| json!(index)).collect());
    let body = openai_request(
        json!([{"role": "user", "content": "hi"}]),
        json!({"future_array": big_array, "max_tokens": 5}),
    );
    let (_, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    let loss = losses
        .iter()
        .find(|loss| loss.path == "/future_array")
        .unwrap();
    assert_eq!(loss.value, None, "large arrays are not retained in a loss");
}

#[test]
fn identical_losses_are_deduplicated() {
    // `system_fingerprint` appears on every OpenAI chunk; it is one loss.
    let chunk = |content: &str| {
        data_frame(&json!({
            "id": "c1", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "system_fingerprint": "fp",
            "choices": [{"index": 0, "delta": {"content": content}, "logprobs": null, "finish_reason": null}],
            "usage": null
        }))
    };
    let body = format!(
        "{}{}{}",
        chunk("a"),
        chunk("b"),
        data_frame(&json!({
            "id": "c1", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {}, "logprobs": null, "finish_reason": "stop"}],
            "usage": null
        }))
    );
    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, &body, &options());
    assert_eq!(
        losses
            .iter()
            .filter(|loss| loss.path == "/system_fingerprint")
            .count(),
        1,
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn strict_mode_turns_any_loss_into_an_error() {
    let lossy = [
        (
            nazgul::Direction::Input,
            OPENAI,
            ANTHROPIC,
            openai_request(json!([{"role": "user", "content": "hi"}]), json!({})),
        ),
        (
            nazgul::Direction::Input,
            ANTHROPIC,
            OPENAI,
            anthropic_request(
                json!([{"role": "user", "content": "hi"}]),
                json!({"top_k": 5}),
            ),
        ),
        (
            nazgul::Direction::Output,
            ANTHROPIC,
            OPENAI,
            anthropic_message(
                json!([{"type": "text", "text": "x"}]),
                "end_turn",
                json!({}),
            ),
        ),
        (
            nazgul::Direction::Output,
            OPENAI,
            ANTHROPIC,
            openai_completion(
                json!({"role": "assistant", "content": "x"}),
                "stop",
                json!({}),
            ),
        ),
    ];
    let strict = options_with(nazgul::ThinkingField::ReasoningContent, true);
    for (direction, from, to, body) in lossy {
        let error = nazgul::convert_with_options(direction, from, to, &body.to_string(), &strict)
            .expect_err("strict mode must reject a lossy conversion");
        match error {
            nazgul::Error::Lossy { losses } => assert!(!losses.is_empty()),
            other => panic!("expected Error::Lossy, got {other}"),
        }
    }

    // A conversion that reports no loss must pass strict mode.
    let clean = anthropic_request(json!([{"role": "user", "content": "hi"}]), json!({}));
    nazgul::convert_with_options(
        nazgul::Direction::Input,
        ANTHROPIC,
        OPENAI,
        &clean.to_string(),
        &strict,
    )
    .expect("a lossless conversion must pass strict mode");
}

// ---------------------------------------------------------------------------
// Lossless round trips must preserve every value
// ---------------------------------------------------------------------------

/// Scalar leaf values of a JSON document, skipping nulls and values that may
/// simply be omitted as protocol defaults (`false`, `0`, empty strings).
fn leaf_values(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Null => {}
        Value::Bool(false) => {}
        Value::Number(number) if number.as_f64() == Some(0.0) => {}
        Value::String(text) => {
            if text.is_empty() {
                return;
            }
            out.push(text.clone());
            if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                leaf_values(&parsed, out);
            }
        }
        Value::Bool(_) | Value::Number(_) => out.push(value.to_string()),
        Value::Array(items) => {
            for item in items {
                leaf_values(item, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                leaf_values(item, out);
            }
        }
    }
}

fn assert_values_survive(label: &str, source: &Value, round_tripped: &Value) {
    let mut source_values = Vec::new();
    leaf_values(source, &mut source_values);
    let mut target_values = Vec::new();
    leaf_values(round_tripped, &mut target_values);
    let missing: Vec<&String> = source_values
        .iter()
        .filter(|value| !target_values.contains(value))
        .collect();
    assert!(
        missing.is_empty(),
        "{label}: values disappeared in a lossless round trip: {missing:?}\nsource: {source}\nround-trip: {round_tripped}"
    );
}

#[test]
fn lossless_round_trips_preserve_every_value() {
    let options = ConversionOptions::default();
    let cases: Vec<(&str, Value)> = vec![
        (
            "anthropic request: text and tools",
            anthropic_request(
                json!([
                    {"role": "user", "content": "weather?"},
                    {"role": "assistant", "content": [
                        {"type": "text", "text": "checking"},
                        {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF"}}
                    ]},
                    {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "sunny"}]}
                ]),
                json!({
                    "system": "You are terse.",
                    "tools": [{"name": "get_weather", "description": "d", "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}}],
                    "stop_sequences": ["END"],
                    "temperature": 0.5,
                    "top_p": 0.9,
                    "metadata": {"user_id": "u1"}
                }),
            ),
        ),
        (
            "openai request: text, tools and tool results",
            openai_request(
                json!([
                    {"role": "system", "content": "You are terse."},
                    {"role": "user", "content": "weather?"},
                    {"role": "assistant", "content": null, "tool_calls": [
                        {"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}}
                    ]},
                    {"role": "tool", "tool_call_id": "call_1", "content": "sunny"}
                ]),
                json!({
                    "tools": [{"type": "function", "function": {"name": "get_weather", "description": "d", "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}}],
                    "stop": ["END"],
                    "temperature": 0.5,
                    "top_p": 0.9,
                    "max_tokens": 100,
                    "user": "u1",
                    "reasoning_effort": "high"
                }),
            ),
        ),
        (
            "anthropic response: text and tool use",
            anthropic_message(
                json!([
                    {"type": "text", "text": "answer"},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF"}}
                ]),
                "tool_use",
                json!({"usage": {"input_tokens": 10, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 5}}),
            ),
        ),
        (
            "openai response: text and tool calls",
            openai_completion(
                json!({"role": "assistant", "content": "answer",
                       "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}}]}),
                "tool_calls",
                json!({}),
            ),
        ),
    ];

    for (label, source) in cases {
        let forward = if label.starts_with("anthropic") {
            "anthropic"
        } else {
            "openai"
        };
        let (from, to) = if forward == "anthropic" {
            (ANTHROPIC, OPENAI)
        } else {
            (OPENAI, ANTHROPIC)
        };
        let direction = if label.contains("response") {
            nazgul::Direction::Output
        } else {
            nazgul::Direction::Input
        };
        // OpenAPI responses have a creation timestamp that Anthropic cannot
        // represent; it is reported as a loss and cannot survive the trip.
        let mut source = source;
        if direction == nazgul::Direction::Output && forward == "openai" {
            source.as_object_mut().unwrap().remove("created");
        }
        let expect_reported = |losses: &[Loss]| {
            let unexpected: Vec<&Loss> = losses
                .iter()
                .filter(|loss| loss.path != "/created")
                .collect();
            assert!(
                unexpected.is_empty(),
                "{label}: unexpected losses: {}",
                describe_losses(&unexpected.into_iter().cloned().collect::<Vec<_>>())
            );
        };
        let (back, back_losses) = if direction == nazgul::Direction::Input {
            let intermediate = convert_input_with(from, to, &source, &options);
            expect_reported(&intermediate.1);
            convert_input_with(to, from, &intermediate.0, &options)
        } else {
            let intermediate = convert_output_with(from, to, &source, &options);
            expect_reported(&intermediate.1);
            convert_output_with(to, from, &intermediate.0, &options)
        };
        expect_reported(&back_losses);
        assert_values_survive(label, &source, &back);
    }
}
