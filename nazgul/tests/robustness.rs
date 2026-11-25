//! Robustness: the converter is a gateway component, so malformed, hostile or
//! merely unusual payloads must produce an error, never a panic or a hang.

mod support;

use nazgul::{Direction, StreamConverter};
use serde_json::{Value, json};
use support::*;

fn collect_paths(value: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    out.push(path.clone());
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                path.push(key.clone());
                collect_paths(item, path, out);
                path.pop();
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                path.push(index.to_string());
                collect_paths(item, path, out);
                path.pop();
            }
        }
        _ => {}
    }
}

fn get_mut<'a>(value: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    let mut current = value;
    for segment in path {
        current = match current {
            Value::Object(map) => map.get_mut(segment)?,
            Value::Array(items) => items.get_mut(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn mutate(value: &mut Value, rng: &mut Rng) {
    let mut paths = Vec::new();
    collect_paths(value, &mut Vec::new(), &mut paths);
    let path = paths[rng.below(paths.len())].clone();
    let Some(slot) = get_mut(value, &path) else {
        return;
    };
    match rng.below(7) {
        0 => {
            if let Value::Object(map) = slot
                && !map.is_empty()
            {
                let index = rng.below(map.len());
                let key = map.keys().nth(index).unwrap().clone();
                map.remove(&key);
            }
        }
        1 => *slot = Value::Null,
        2 => *slot = json!(0),
        3 => *slot = Value::String(String::new()),
        4 => *slot = json!([]),
        5 => *slot = json!({}),
        _ => {
            if let Value::Object(map) = slot {
                map.insert(
                    format!("unknown_{}", rng.below(100)),
                    json!({"x": [1, 2, 3]}),
                );
            } else {
                *slot = Value::Bool(true);
            }
        }
    }
}

fn fixtures() -> Vec<(Direction, nazgul::Format, nazgul::Format, Value)> {
    vec![
        (
            Direction::Input,
            OPENAI,
            ANTHROPIC,
            openai_request(
                json!([
                    {"role": "system", "content": "s"},
                    {"role": "user", "content": "u"},
                    {"role": "assistant", "content": null, "tool_calls": [
                        {"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}
                    ]},
                    {"role": "tool", "tool_call_id": "call_1", "content": "r"}
                ]),
                json!({
                    "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
                    "max_tokens": 10,
                    "temperature": 0.5,
                    "stream": true
                }),
            ),
        ),
        (
            Direction::Input,
            ANTHROPIC,
            OPENAI,
            anthropic_request(
                json!([
                    {"role": "user", "content": [{"type": "text", "text": "u"}, {"type": "image", "source": {"type": "url", "url": "https://e"}}]},
                    {"role": "assistant", "content": [
                        {"type": "thinking", "thinking": "t", "signature": "s"},
                        {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"a": 1}}
                    ]},
                    {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "r"}]}
                ]),
                json!({"tools": [{"name": "f", "input_schema": {"type": "object"}}], "thinking": {"type": "adaptive"}, "system": "sys"}),
            ),
        ),
        (
            Direction::Output,
            ANTHROPIC,
            OPENAI,
            anthropic_message(
                json!([
                    {"type": "text", "text": "answer"},
                    {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"a": 1}}
                ]),
                "tool_use",
                json!({"usage": {"input_tokens": 1, "output_tokens": 2}}),
            ),
        ),
        (
            Direction::Output,
            OPENAI,
            ANTHROPIC,
            openai_completion(
                json!({"role": "assistant", "content": "answer"}),
                "stop",
                json!({"usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}}),
            ),
        ),
    ]
}

#[test]
fn mutated_payloads_never_panic() {
    let mut rng = Rng::new(0x5A17_2026_0001);
    for (direction, from, to, fixture) in fixtures() {
        let original = fixture.to_string();
        for _ in 0..250 {
            let mut value = fixture.clone();
            for _ in 0..1 + rng.below(3) {
                mutate(&mut value, &mut rng);
            }
            let body = value.to_string();
            let result = nazgul::convert_with_options(direction, from, to, &body, &options());
            // Unmodified bodies must always convert.
            if body == original {
                result.expect("the original fixture must convert");
            }
        }
    }
}

#[test]
fn mutated_streams_never_panic() {
    let openai_stream = openai_stream_for_completion(&openai_completion(
        json!({"role": "assistant", "content": "answer",
               "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}]}),
        "tool_calls",
        json!({}),
    ));
    let anthropic_stream = anthropic_stream_for_message(&anthropic_message(
        json!([{"type": "text", "text": "answer"}, {"type": "tool_use", "id": "t", "name": "f", "input": {"a": 1}}]),
        "tool_use",
        json!({}),
    ));
    let mut rng = Rng::new(0x5A17_2026_0002);
    for (from, to, original) in [
        (OPENAI, ANTHROPIC, openai_stream),
        (ANTHROPIC, OPENAI, anthropic_stream),
    ] {
        let mut converter =
            StreamConverter::new(Direction::Output, from, to, options()).expect("converter");
        converter
            .push(original.as_bytes())
            .expect("original stream");
        converter.finish().expect("finish");

        for _ in 0..250 {
            let mut bytes = original.clone().into_bytes();
            for _ in 0..1 + rng.below(4) {
                let index = rng.below(bytes.len());
                bytes[index] = b"{}[]\":,\n abc0123456789"[rng.below(20)];
            }
            let mut converter =
                StreamConverter::new(Direction::Output, from, to, options()).expect("converter");
            let _ = converter.push(&bytes);
            let _ = converter.finish();
        }
    }
}

#[test]
fn empty_and_non_json_bodies_are_rejected() {
    for body in [
        "", "   ", "\n\t", "not json", "null", "42", "\"text\"", "true",
    ] {
        let error = nazgul::convert(Direction::Input, OPENAI, ANTHROPIC, body).unwrap_err();
        assert!(
            matches!(
                error,
                nazgul::Error::InvalidBody { .. } | nazgul::Error::Json { .. }
            ),
            "{body:?}: {error}"
        );
    }
    let error = nazgul::convert(Direction::Output, ANTHROPIC, OPENAI, "   ").unwrap_err();
    assert!(
        matches!(error, nazgul::Error::InvalidBody { .. }),
        "{error}"
    );
}

#[test]
fn deeply_nested_json_is_rejected_without_overflow() {
    let mut nested = String::from("[");
    for _ in 0..10_000 {
        nested.push('[');
    }
    for _ in 0..10_000 {
        nested.push(']');
    }
    nested.push(']');
    let body = format!("{{\"model\":\"m\",\"max_tokens\":1,\"messages\":{nested}}}");
    let error = nazgul::convert(Direction::Input, OPENAI, ANTHROPIC, &body).unwrap_err();
    assert!(matches!(error, nazgul::Error::Json { .. }), "{error}");
}

#[test]
fn large_tool_arguments_are_preserved() {
    let payload = format!("{{\"blob\":\"{}\"}}", "x".repeat(512 * 1024));
    let body = openai_request(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "f", "arguments": payload}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "ok"}
        ]),
        json!({"max_tokens": 5}),
    );
    let (converted, losses) = convert_input(OPENAI, ANTHROPIC, &body);
    let input = &converted["messages"][1]["content"][0]["input"]["blob"];
    assert_eq!(input.as_str().unwrap().len(), 512 * 1024);
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn unicode_round_trips_exactly() {
    let text = "你好 🙂 \u{1F600} \"quotes\" \\ backslash \n newline \t tab \u{0007} bell";
    let body = openai_request(
        json!([{"role": "user", "content": text}]),
        json!({"max_tokens": 5}),
    );
    let (converted, _) = convert_input(OPENAI, ANTHROPIC, &body);
    assert_eq!(converted["messages"][0]["content"][0]["text"], text);
}

#[test]
fn identity_conversions_are_verbatim() {
    let body = "{ \"model\" : \"m\",\n  \"messages\": [] }";
    for direction in [Direction::Input, Direction::Output] {
        for format in [OPENAI, ANTHROPIC] {
            let output = nazgul::convert(direction, format, format, body).unwrap();
            assert_eq!(output.body, body);
            assert!(output.losses.is_empty());
        }
    }
    let sse = "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[]}\n\n";
    let output = nazgul::convert(Direction::Output, OPENAI, OPENAI, sse).unwrap();
    assert!(output.is_stream);
    assert_eq!(output.body, sse);
}

#[test]
fn identity_conversions_bypass_validation_and_strict_mode() {
    // Same-format payloads are forwarded untouched: they are not parsed, so
    // even invalid JSON passes through and strict mode has nothing to reject.
    let body = "{not even json";
    for direction in [Direction::Input, Direction::Output] {
        for format in [OPENAI, ANTHROPIC] {
            let output = nazgul::convert_with_options(
                direction,
                format,
                format,
                body,
                &nazgul::ConversionOptions {
                    strict: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(output.body, body);
            assert!(output.losses.is_empty());
        }
    }
}

#[test]
fn unknown_stream_events_and_fields_are_reported_not_fatal() {
    let stream = format!(
        "{}{}{}",
        event_frame(
            "message_start",
            &json!({"type": "message_start", "message": {
            "id": "m", "type": "message", "role": "assistant", "model": "m",
            "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 0}}})
        ),
        event_frame("future_event", &json!({"type": "future_event", "x": 1})),
        event_frame("message_stop", &json!({"type": "message_stop"})),
    );
    let (_, losses) = convert_stream(ANTHROPIC, OPENAI, &stream, &options());
    expect_loss_kind(&losses, nazgul::LossKind::Dropped);

    let stream = format!(
        "{}{}{}",
        data_frame(
            &json!({"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {"content": "x", "future_delta_field": 1}, "finish_reason": null, "logprobs": null,
                         "future_choice_field": true}], "usage": null, "future_chunk_field": {}})
        ),
        data_frame(
            &json!({"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop", "logprobs": null}], "usage": null})
        ),
        "data: [DONE]\n\n",
    );
    let (_, losses) = convert_stream(OPENAI, ANTHROPIC, &stream, &options());
    expect_loss_kind(&losses, nazgul::LossKind::Dropped);
}

#[test]
fn stream_converter_rejects_invalid_configurations() {
    assert!(matches!(
        StreamConverter::new(Direction::Input, OPENAI, ANTHROPIC, options()).unwrap_err(),
        nazgul::Error::Unsupported { .. }
    ));
    assert!(matches!(
        StreamConverter::new(Direction::Output, OPENAI, OPENAI, options()).unwrap_err(),
        nazgul::Error::Unsupported { .. }
    ));
}
