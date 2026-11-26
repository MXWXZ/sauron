//! OpenAI Chat Completions request → Anthropic Messages request conformance.
//!
//! Every test converts a spec-shaped OpenAI request, validates the complete
//! Anthropic output against the official request schema, and checks that the
//! unavoidable information losses are reported at their source location.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn convert(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_input(OPENAI, ANTHROPIC, body);
    validate_anthropic_request(&value);
    assert_anthropic_tool_pairing(&value);
    (value, losses)
}

/// Convert without validating the output first: used by tests that prove that
/// the produced output violates the Anthropic schema.
fn convert_unvalidated(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    convert_input(OPENAI, ANTHROPIC, body)
}

use support::openai_request as minimal;

#[test]
fn minimal_request_needs_a_synthesized_token_limit() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({}),
    ));
    assert_eq!(body["model"], "gpt-x");
    assert_eq!(body["max_tokens"], 32000);
    assert_eq!(
        body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}])
    );
    expect_losses(&losses, &[("/max_tokens", LossKind::Synthesized)]);
    assert_eq!(losses.len(), 1, "{}", describe_losses(&losses));
}

#[test]
fn sampling_parameters_are_dropped_for_anthropic() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "max_tokens": 100,
            "temperature": 0.5,
            "top_p": 0.8,
            "stop": ["END", "STOP"],
            "stream": true
        }),
    ));
    assert_eq!(body["max_tokens"], 100);
    assert!(body.get("temperature").is_none());
    assert!(body.get("top_p").is_none());
    assert_eq!(body["stop_sequences"], json!(["END", "STOP"]));
    assert_eq!(body["stream"], true);
    assert!(!body.as_object().unwrap().contains_key("stream_options"));
    expect_losses(
        &losses,
        &[
            ("/temperature", LossKind::Dropped),
            ("/top_p", LossKind::Dropped),
        ],
    );
    assert_eq!(losses.len(), 2, "{}", describe_losses(&losses));
}

#[test]
fn single_string_stop_becomes_one_sequence() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"stop": "END", "max_tokens": 5}),
    ));
    assert_eq!(body["stop_sequences"], json!(["END"]));
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn max_completion_tokens_is_the_preferred_limit() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"max_completion_tokens": 64}),
    ));
    assert_eq!(body["max_tokens"], 64);
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"max_completion_tokens": 64, "max_tokens": 32}),
    ));
    assert_eq!(body["max_tokens"], 64);
    expect_losses(&losses, &[("/max_tokens", LossKind::Dropped)]);
}

#[test]
fn leading_system_and_developer_messages_become_system_blocks() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "system", "content": "sys"},
            {"role": "developer", "content": [{"type": "text", "text": "dev"}]},
            {"role": "user", "content": "hi"}
        ]),
        json!({"max_tokens": 5}),
    ));
    assert_eq!(
        body["system"],
        json!([
            {"type": "text", "text": "sys"},
            {"type": "text", "text": "dev"}
        ])
    );
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    expect_losses(&losses, &[("/messages/1/role", LossKind::Approximated)]);
    assert!(
        !losses.iter().any(|loss| loss.path.contains("content")),
        "content itself is preserved: {}",
        describe_losses(&losses)
    );
}

#[test]
fn mid_conversation_system_message_keeps_its_position() {
    // Both protocols support a system-role message inside `messages`; this is a
    // faithful mapping that loses nothing.
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "system", "content": "mid"}
        ]),
        json!({"max_tokens": 5}),
    ));
    assert_eq!(body["messages"][1]["role"], "system");
    assert_eq!(body["messages"][1]["content"][0]["text"], "mid");
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn message_names_are_reported_when_dropped() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "system", "content": "s", "name": "sys"},
            {"role": "user", "content": "u", "name": "bob"},
            {"role": "assistant", "content": "a", "name": "alice"}
        ]),
        json!({"max_tokens": 5}),
    ));
    for message in body["messages"].as_array().unwrap() {
        assert!(!message.as_object().unwrap().contains_key("name"));
    }
    expect_loss_kind(&losses, LossKind::Dropped);
    assert_eq!(
        losses
            .iter()
            .filter(|loss| loss.path.ends_with("/name") && loss.kind == LossKind::Dropped)
            .count(),
        3,
        "each dropped `name` must be reported once: {}",
        describe_losses(&losses)
    );
}

#[test]
fn user_text_parts_become_text_blocks() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"}
        ])
    );
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn image_url_variants_become_image_sources() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}},
            {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,/9j/4AAQ", "detail": "low"}},
            {"type": "image_url", "image_url": {"url": "data:image/gif;base64,R0lGOD"}},
            {"type": "image_url", "image_url": {"url": "data:image/webp;base64,UklGR"}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    let content = &body["messages"][0]["content"];
    assert_eq!(
        content[1]["source"],
        json!({"type": "url", "url": "https://example.com/a.png"})
    );
    assert_eq!(
        content[2]["source"],
        json!({"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="})
    );
    assert_eq!(content[3]["source"]["media_type"], "image/jpeg");
    assert_eq!(content[4]["source"]["media_type"], "image/gif");
    assert_eq!(content[5]["source"]["media_type"], "image/webp");
    expect_loss_kind(&losses, LossKind::Dropped); // `detail`
    expect_no_losses(
        &losses,
        &[
            "/messages/0/content/2/source",
            "/messages/0/content/3/source",
        ],
    );
}

#[test]
fn image_with_non_image_data_url_is_invalid() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "data:text/plain;base64,aGVsbG8="}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    expect_loss_kind(&losses, LossKind::Invalid);
    assert!(
        !body["messages"][0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["type"] == "image"),
        "an image with a non-image media type cannot be represented: {body}"
    );
}

#[test]
fn all_content_dropped_produces_a_non_empty_placeholder() {
    // If every content part cannot be represented, the placeholder text block
    // must satisfy Anthropic's `TextBlockParam.text` minLength of 1.
    let (body, losses) = convert_unvalidated(&minimal(
        json!([{"role": "user", "content": [
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    expect_loss_kind(&losses, LossKind::Synthesized);
    assert_eq!(body["messages"][0]["content"][0]["text"], " ");
    validate_anthropic_request(&body);
}

#[test]
fn input_audio_cannot_be_represented() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "listen"},
            {"type": "input_audio", "input_audio": {"data": "AAAA", "format": "wav"}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    expect_loss_kind(&losses, LossKind::Dropped);
    expect_no_losses(&losses, &["/messages/0/content/0"]);
}

#[test]
fn file_references_become_image_or_document_sources() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "file", "file": {"filename": "a.png", "file_id": "file-png"}},
            {"type": "file", "file": {"file_id": "file-unknown"}},
            {"type": "file", "file": {"filename": "no-data.txt"}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    let content = &body["messages"][0]["content"];
    assert_eq!(content[0]["type"], "image");
    assert_eq!(
        content[0]["source"],
        json!({"type": "file", "file_id": "file-png"})
    );
    assert_eq!(content[1]["type"], "document");
    assert_eq!(
        content[1]["source"],
        json!({"type": "file", "file_id": "file-unknown"})
    );
    expect_losses(
        &losses,
        &[
            ("/messages/0/content/1/file", LossKind::Approximated),
            ("/messages/0/content/2", LossKind::Invalid),
        ],
    );
}

#[test]
fn file_data_is_a_data_url() {
    // OpenAI's `file_data` is a base64 data URL (`data:<mime>;base64,<data>`).
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "file", "file": {"filename": "doc.pdf", "file_data": "data:application/pdf;base64,JVBERi0="}},
            {"type": "file", "file": {"filename": "notes.txt", "file_data": "data:text/plain;base64,aGVsbG8="}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    let content = &body["messages"][0]["content"];
    assert_eq!(
        content[0]["source"],
        json!({"type": "base64", "media_type": "application/pdf", "data": "JVBERi0="}),
        "the data URL prefix must be stripped before it reaches Anthropic"
    );
    assert_eq!(
        content[1]["source"],
        json!({"type": "text", "media_type": "text/plain", "data": "hello"})
    );
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn raw_base64_text_file_is_converted_from_the_filename_hint() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "file", "file": {"filename": "notes.txt", "file_data": "aGVsbG8="}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    assert_eq!(
        body["messages"][0]["content"][0]["source"],
        json!({"type": "text", "media_type": "text/plain", "data": "hello"})
    );
    expect_losses(
        &losses,
        &[(
            "/messages/0/content/0/file/file_data",
            LossKind::Approximated,
        )],
    );
}

#[test]
fn unsupported_binary_file_is_reported() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "read this"},
            {"type": "file", "file": {"filename": "archive.zip", "file_data": "UEsDBBQ="}}
        ]}]),
        json!({"max_tokens": 5}),
    ));
    expect_losses(
        &losses,
        &[("/messages/0/content/1/file/file_data", LossKind::Invalid)],
    );
}

#[test]
fn assistant_tool_calls_become_tool_use_blocks() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "weather?"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "weather", "arguments": "{\"city\":\"SF\"}"}},
                {"id": "call_2", "type": "function", "function": {"name": "noop", "arguments": ""}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "sunny"},
            {"role": "tool", "tool_call_id": "call_2", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]}
        ]),
        json!({"max_tokens": 10}),
    ));
    assert_eq!(
        body["messages"][1]["content"],
        json!([
            {"type": "tool_use", "id": "call_1", "name": "weather", "input": {"city": "SF"}},
            {"type": "tool_use", "id": "call_2", "name": "noop", "input": {}}
        ])
    );
    assert_eq!(body["messages"][2]["role"], "user");
    assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call_1");
    assert_eq!(body["messages"][2]["content"][0]["content"], "sunny");
    assert_eq!(
        body["messages"][2]["content"][1]["content"],
        json!([{"type": "text", "text": "a"}, {"type": "text", "text": "b"}])
    );
    expect_losses(
        &losses,
        &[(
            "/messages/1/tool_calls/1/function/arguments",
            LossKind::Synthesized,
        )],
    );
}

#[test]
fn invalid_tool_arguments_must_not_break_tool_pairing() {
    // A tool call whose arguments cannot be parsed as a JSON object must not
    // vanish while its tool result stays behind: Anthropic rejects a
    // tool_result without a preceding tool_use, so the pair has to stay
    // convertible as a whole (e.g. `input: {}` plus an Invalid loss).
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_ok", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}},
                {"id": "call_bad", "type": "function", "function": {"name": "f", "arguments": "not json"}}
            ]},
            {"role": "tool", "tool_call_id": "call_ok", "content": "ok"},
            {"role": "tool", "tool_call_id": "call_bad", "content": "bad"}
        ]),
        json!({"max_tokens": 10}),
    ));
    expect_losses(
        &losses,
        &[(
            "/messages/1/tool_calls/1/function/arguments",
            LossKind::Invalid,
        )],
    );
    let tool_use_ids: Vec<&str> = body["messages"][1]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| block["type"] == "tool_use")
        .map(|block| block["id"].as_str().unwrap())
        .collect();
    assert!(
        tool_use_ids.contains(&"call_bad"),
        "tool_use for call_bad must survive so its tool_result stays valid: {body}"
    );
}

#[test]
fn legacy_functions_and_function_role_are_converted() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "function_call": {"name": "f", "arguments": "{\"x\":1}"}},
            {"role": "function", "name": "f", "content": "ok"}
        ]),
        json!({
            "functions": [{"name": "f", "description": "d", "parameters": {"type": "object"}}],
            "function_call": "auto",
            "max_tokens": 10
        }),
    ));
    assert_eq!(body["tools"][0]["name"], "f");
    assert_eq!(body["tool_choice"], json!({"type": "auto"}));
    assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
    assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(
        body["messages"][2]["content"][0]["tool_use_id"],
        body["messages"][1]["content"][0]["id"]
    );
    expect_losses(
        &losses,
        &[
            ("/functions", LossKind::Approximated),
            ("/function_call", LossKind::Approximated),
        ],
    );
}

#[test]
fn refusal_content_becomes_text() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "t"},
                {"type": "refusal", "refusal": "no"}
            ], "refusal": "also no"}
        ]),
        json!({"max_tokens": 5}),
    ));
    assert_eq!(body["messages"][1]["content"][0]["text"], "t");
    assert_eq!(body["messages"][1]["content"][1]["text"], "no");
    assert_eq!(body["messages"][1]["content"][2]["text"], "also no");
    expect_loss_kind(&losses, LossKind::Approximated);
}

#[test]
fn reasoning_history_without_a_signature_is_reported() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "answer", "reasoning_content": "thought"}
        ]),
        json!({"max_tokens": 5}),
    ));
    expect_loss_kind(&losses, LossKind::Dropped);
    assert_eq!(
        body["messages"][1]["content"],
        json!([{"type": "text", "text": "answer"}])
    );
}

#[test]
fn tool_choice_matrix() {
    let tools =
        json!([{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}]);
    for (choice, expected) in [
        (json!("none"), json!({"type": "none"})),
        (json!("auto"), json!({"type": "auto"})),
        (json!("required"), json!({"type": "any"})),
        (
            json!({"type": "function", "function": {"name": "f"}}),
            json!({"type": "tool", "name": "f"}),
        ),
    ] {
        let (body, losses) = convert(&minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"tools": tools, "tool_choice": choice, "max_tokens": 5}),
        ));
        assert_eq!(body["tool_choice"], expected, "tool_choice {choice}");
        assert!(
            losses.is_empty(),
            "tool_choice {choice}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn allowed_tools_and_unknown_tool_choice_are_reported() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
            "tool_choice": {"type": "allowed_tools", "allowed_tools": {"mode": "auto", "tools": []}},
            "max_tokens": 5
        }),
    ));
    assert_eq!(body["tool_choice"], json!({"type": "auto"}));
    expect_losses(&losses, &[("/tool_choice", LossKind::Dropped)]);
}

#[test]
fn parallel_tool_calls_map_to_disable_parallel_tool_use() {
    let tools =
        json!([{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}]);
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"tools": tools, "tool_choice": "auto", "parallel_tool_calls": false, "max_tokens": 5}),
    ));
    assert_eq!(body["tool_choice"]["disable_parallel_tool_use"], true);
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    let (body, _) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"tools": tools, "tool_choice": "none", "parallel_tool_calls": false, "max_tokens": 5}),
    ));
    assert_eq!(body["tool_choice"], json!({"type": "none"}));
}

#[test]
fn function_tool_schemas_are_valid_anthropic_input_schemas() {
    let (_, _losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "tools": [
                {"type": "function", "function": {"name": "explicit", "parameters": {"type": "object", "properties": {"a": {"type": "string"}}}}},
                {"type": "function", "function": {"name": "no_parameters"}},
                {"type": "function", "function": {"name": "no_type", "parameters": {"properties": {"a": {"type": "string"}}}}}
            ],
            "max_tokens": 5
        }),
    ));
}

#[test]
fn custom_tools_have_no_anthropic_equivalent() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "tools": [
                {"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}},
                {"type": "custom", "custom": {"name": "grammar", "format": {"type": "text"}}}
            ],
            "max_tokens": 5
        }),
    ));
    assert_eq!(body["tools"].as_array().unwrap().len(), 2);
    assert_eq!(body["tools"][1]["name"], "grammar");
    assert_eq!(
        body["tools"][1]["input_schema"],
        json!({
            "type": "object",
            "properties": {"input": {"type": "string"}},
            "required": ["input"]
        })
    );
    expect_losses(&losses, &[("/tools/1", LossKind::Approximated)]);
    expect_losses(&losses, &[("/tools/1/custom/format", LossKind::Dropped)]);
}

#[test]
fn reasoning_effort_matrix() {
    for (effort, expected) in [
        ("none", json!({"thinking": {"type": "disabled"}})),
        ("low", json!({"output_config": {"effort": "low"}})),
        ("medium", json!({"output_config": {"effort": "medium"}})),
        ("high", json!({"output_config": {"effort": "high"}})),
        ("xhigh", json!({"output_config": {"effort": "xhigh"}})),
        ("max", json!({"output_config": {"effort": "max"}})),
    ] {
        let (body, losses) = convert(&minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"reasoning_effort": effort, "max_tokens": 5000}),
        ));
        let expected = expected.as_object().unwrap();
        for (key, value) in expected {
            assert_eq!(&body[key], value, "reasoning_effort {effort}");
        }
        assert!(
            losses.is_empty(),
            "reasoning_effort {effort}: {}",
            describe_losses(&losses)
        );
    }

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"reasoning_effort": "minimal", "max_tokens": 5000}),
    ));
    assert_eq!(body["output_config"]["effort"], "low");
    expect_loss_kind(&losses, LossKind::Approximated);
}

#[test]
fn structured_output_formats() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "response_format": {"type": "json_schema", "json_schema": {
                "name": "out", "description": "d", "strict": true,
                "schema": {"type": "object", "properties": {"x": {"type": "string"}}}
            }},
            "max_tokens": 5
        }),
    ));
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(
        body["output_config"]["format"]["schema"]["properties"]["x"]["type"],
        "string"
    );
    expect_loss_for(&losses, "name", LossKind::Dropped);
    expect_loss_for(&losses, "description", LossKind::Dropped);

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"response_format": {"type": "json_object"}, "max_tokens": 5}),
    ));
    // Anthropic structured outputs cannot represent arbitrary-key objects.
    assert!(
        body.get("output_config").is_none() || body["output_config"].get("format").is_none(),
        "{body}"
    );
    expect_loss_for(&losses, "response_format", LossKind::Dropped);

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"response_format": {"type": "text"}, "max_tokens": 5}),
    ));
    assert!(!body.as_object().unwrap().contains_key("output_config"));
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn service_tier_matrix() {
    for (tier, expected) in [
        ("auto", "auto"),
        ("default", "standard_only"),
        ("flex", "standard_only"),
        ("scale", "standard_only"),
        ("priority", "auto"),
        ("fast", "auto"),
    ] {
        let (body, losses) = convert(&minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"service_tier": tier, "max_tokens": 5}),
        ));
        assert_eq!(body["service_tier"], expected, "service_tier {tier}");
        if matches!(tier, "priority" | "fast") {
            assert_eq!(body["speed"], "fast", "service_tier {tier}");
        }
        if matches!(tier, "flex" | "scale") {
            expect_losses(&losses, &[("/service_tier", LossKind::Approximated)]);
        } else {
            assert!(losses.is_empty(), "{}", describe_losses(&losses));
        }
    }
}

#[test]
fn prompt_cache_options_map_to_top_level_cache_control() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"prompt_cache_options": {"mode": "implicit", "ttl": "30m"}, "max_tokens": 5}),
    ));
    assert_eq!(
        body["cache_control"],
        json!({"type": "ephemeral", "ttl": "1h"})
    );
    expect_loss_kind(&losses, LossKind::Approximated);

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"prompt_cache_retention": "24h", "max_tokens": 5}),
    ));
    assert_eq!(body["cache_control"]["type"], "ephemeral");
    expect_loss_for(&losses, "prompt_cache_retention", LossKind::Approximated);
}

#[test]
fn identity_and_metadata() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"user": "u1", "max_tokens": 5}),
    ));
    assert_eq!(body["metadata"], json!({"user_id": "u1"}));
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"metadata": {"user_id": "m1", "trace": "t"}, "max_tokens": 5}),
    ));
    assert_eq!(body["metadata"], json!({"user_id": "m1"}));
    expect_losses(&losses, &[("/metadata/trace", LossKind::Dropped)]);
}

#[test]
fn every_unsupported_openai_field_is_reported() {
    let fields = [
        ("n", json!(2)),
        ("logprobs", json!(true)),
        ("top_logprobs", json!(3)),
        ("logit_bias", json!({"1": 1})),
        ("seed", json!(42)),
        ("prediction", json!({"type": "content", "content": "x"})),
        ("audio", json!({"voice": "alloy", "format": "wav"})),
        ("modalities", json!(["text", "audio"])),
        ("verbosity", json!("low")),
        ("safety_identifier", json!("s")),
        ("prompt_cache_key", json!("k")),
        ("store", json!(true)),
        ("frequency_penalty", json!(0.5)),
        ("presence_penalty", json!(0.5)),
        ("moderation", json!({"model": "omni-moderation-latest"})),
    ];
    for (field, value) in fields {
        let mut body = json!({field: value, "max_tokens": 5});
        if field == "top_logprobs" {
            body["logprobs"] = json!(true);
        }
        let (_, losses) = convert(&minimal(json!([{"role": "user", "content": "hi"}]), body));
        expect_losses(
            &losses,
            &[(format!("/{field}").as_str(), LossKind::Dropped)],
        );
    }

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"web_search_options": {"search_context_size": "low"}, "max_tokens": 5}),
    ));
    assert_eq!(body["tools"][0]["type"], "web_search_20250305");
    expect_losses(
        &losses,
        &[("/web_search_options/search_context_size", LossKind::Dropped)],
    );

    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"stream_options": {"include_usage": true, "include_obfuscation": true}, "max_tokens": 5}),
    ));
    expect_losses(
        &losses,
        &[("/stream_options/include_obfuscation", LossKind::Dropped)],
    );
    expect_no_losses(&losses, &["/stream_options/include_usage"]);
}

#[test]
fn unknown_fields_are_reported_with_their_source_path() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi", "future_field": true}]),
        json!({"future_top_level": {"x": 1}, "max_tokens": 5}),
    ));
    expect_losses(
        &losses,
        &[
            ("/future_top_level", LossKind::Dropped),
            ("/messages/0/future_field", LossKind::Dropped),
        ],
    );
}

#[test]
fn sampling_out_of_source_range_is_rejected() {
    let error = convert_input_error(
        OPENAI,
        ANTHROPIC,
        &minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"temperature": 2.5, "max_tokens": 5}),
        ),
    );
    assert!(
        matches!(error, nazgul::Error::InvalidBody { .. }),
        "{error}"
    );

    let error = convert_input_error(
        OPENAI,
        ANTHROPIC,
        &minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"top_p": 1.5, "max_tokens": 5}),
        ),
    );
    assert!(
        matches!(error, nazgul::Error::InvalidBody { .. }),
        "{error}"
    );

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"temperature": 1.5, "max_tokens": 5}),
    ));
    assert!(body.get("temperature").is_none());
    expect_losses(&losses, &[("/temperature", LossKind::Dropped)]);
}

#[test]
fn too_many_stop_sequences_are_rejected() {
    // OpenAI documents a maximum of four stop sequences; the request is invalid.
    let error = convert_input_error(
        OPENAI,
        ANTHROPIC,
        &minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"stop": ["a", "b", "c", "d", "e"], "max_tokens": 5}),
        ),
    );
    assert!(
        matches!(error, nazgul::Error::InvalidBody { .. }),
        "{error}"
    );
}

#[test]
fn empty_and_null_values_are_handled() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "hi"}
        ]),
        json!({
            "temperature": null,
            "top_p": null,
            "tools": null,
            "tool_choice": null,
            "stream": false,
            "max_tokens": 5
        }),
    ));
    for key in ["temperature", "top_p", "tools", "tool_choice"] {
        assert!(
            !body.as_object().unwrap().contains_key(key),
            "{key} must be omitted"
        );
    }
    assert!(!body.as_object().unwrap().contains_key("stream"));
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn empty_user_text_is_not_valid_anthropic() {
    // Anthropic requires TextBlockParam.text to be non-empty (minLength 1);
    // an empty OpenAI string therefore has no valid direct representation.
    let (body, _losses) = convert_unvalidated(&minimal(
        json!([{"role": "user", "content": ""}]),
        json!({"max_tokens": 5}),
    ));
    assert_ne!(
        body["messages"][0]["content"][0]["text"], "",
        "empty text blocks violate Anthropic's minLength 1"
    );
}

#[test]
fn reasoning_replay_option_emits_unsigned_thinking_blocks() {
    let body = minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "answer", "reasoning_content": "thought"},
            {"role": "user", "content": "again"}
        ]),
        json!({"max_tokens": 5}),
    );

    // Default: the reasoning block is dropped, reported at its source field.
    let (value, losses) = convert(&body);
    assert!(
        !value["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["type"] == "thinking")
    );
    expect_losses(
        &losses,
        &[("/messages/1/reasoning_content", LossKind::Dropped)],
    );

    // Opt-in: replay as an unsigned thinking block (DeepSeek-style upstreams).
    let replay = nazgul::ConversionOptions {
        reasoning_replay: nazgul::ReasoningReplay::UnsignedThinking,
        ..nazgul::ConversionOptions::default()
    };
    let (value, losses) = convert_input_with(OPENAI, ANTHROPIC, &body, &replay);
    validate_anthropic_request(&value);
    assert_eq!(
        value["messages"][1]["content"][0],
        json!({"type": "thinking", "thinking": "thought", "signature": ""})
    );
    expect_losses(
        &losses,
        &[("/messages/1/reasoning_content", LossKind::Synthesized)],
    );
}

#[test]
fn malformed_requests_are_rejected() {
    for body in [
        json!({"messages": [{"role": "user", "content": "hi"}]}),
        json!({"model": "m", "messages": []}),
        json!({"model": "m", "messages": [{"role": "wizard", "content": "hi"}]}),
        json!({"model": "m", "messages": [{"role": "user", "content": 1}]}),
        json!({"model": "m", "messages": [{"role": "user"}]}),
        json!({"model": "m", "max_tokens": -1, "messages": [{"role": "user", "content": "hi"}]}),
    ] {
        let error = convert_input_error(OPENAI, ANTHROPIC, &body);
        assert!(
            matches!(error, nazgul::Error::InvalidBody { .. }),
            "{body} should be rejected, got {error}"
        );
    }
}
