//! Anthropic Messages request → OpenAI Chat Completions request conformance:
//! converts spec-shaped requests, validates the OpenAI output and checks losses.

mod support;

use nazgul::LossKind;
use serde_json::{Value, json};
use support::*;

fn convert(body: &Value) -> (Value, Vec<nazgul::Loss>) {
    let (value, losses) = convert_input(ANTHROPIC, OPENAI, body);
    validate_openai_request(&value);
    assert_openai_tool_pairing(&value);
    (value, losses)
}

use support::anthropic_request as minimal;

fn weather_tool() -> Value {
    json!({
        "name": "get_weather",
        "description": "Get the current weather",
        "input_schema": {
            "type": "object",
            "properties": {"city": {"type": "string"}},
            "required": ["city"]
        }
    })
}

#[test]
fn minimal_request_maps_max_tokens() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({}),
    ));
    assert_eq!(body["model"], "claude-x");
    assert_eq!(body["max_completion_tokens"], 1024);
    assert_eq!(body["messages"], json!([{"role": "user", "content": "hi"}]));
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn system_prompt_string_stays_a_string() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"system": "You are terse."}),
    ));
    assert_eq!(
        body["messages"][0],
        json!({"role": "system", "content": "You are terse."})
    );
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn system_blocks_with_cache_control_become_parts() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"system": [
            {"type": "text", "text": "one", "cache_control": {"type": "ephemeral", "ttl": "1h"}},
            {"type": "text", "text": "two"}
        ]}),
    ));
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type": "text", "text": "one", "prompt_cache_breakpoint": {"mode": "explicit", "ttl": "12h"}},
            {"type": "text", "text": "two"}
        ])
    );
    // Anthropic 1h TTL → OpenAI 12h is a deliberate approximation.
    expect_loss_kind(&losses, LossKind::Approximated);
}

#[test]
fn top_level_cache_control_becomes_prompt_cache_options() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"cache_control": {"type": "ephemeral", "ttl": "1h"}}),
    ));
    assert_eq!(
        body["prompt_cache_options"],
        json!({"mode": "implicit", "ttl": "30m"})
    );
    expect_loss_kind(&losses, LossKind::Approximated);
}

#[test]
fn mid_conversation_system_message_is_preserved() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "hi"},
            {"role": "system", "content": "operator note"}
        ]),
        json!({}),
    ));
    assert_eq!(
        body["messages"][1],
        json!({"role": "system", "content": "operator note"})
    );
    assert!(losses.is_empty(), "{}", describe_losses(&losses));
}

#[test]
fn user_content_blocks_map_to_parts() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}},
            {"type": "image", "source": {"type": "file", "file_id": "file-1"}},
            {"type": "text", "text": "after", "cache_control": {"type": "ephemeral"}}
        ]}]),
        json!({}),
    ));
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}},
            {"type": "text", "text": "after", "prompt_cache_breakpoint": {"mode": "explicit"}}
        ])
    );
    expect_loss_kind(&losses, LossKind::Dropped); // image file → no Chat image source
}

#[test]
fn image_transformations_are_reported() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "image", "source": {"type": "base64", "media_type": "image/webp", "data": "UklGR"},
             "transformations": {"oversized_image": "error"}}
        ]}]),
        json!({}),
    ));
    assert_eq!(
        body["messages"][0]["content"][0]["image_url"]["url"],
        "data:image/webp;base64,UklGR"
    );
    expect_losses(
        &losses,
        &[("/messages/0/content/0/transformations", LossKind::Dropped)],
    );
}

#[test]
fn document_sources_map_to_file_parts() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "document", "title": "doc.pdf", "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0="}},
            {"type": "document", "title": "notes.txt", "source": {"type": "text", "media_type": "text/plain", "data": "hello"}},
            {"type": "document", "source": {"type": "url", "url": "https://example.com/d.pdf"}},
            {"type": "document", "source": {"type": "file", "file_id": "file-doc"}}
        ]}]),
        json!({}),
    ));
    let content = body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(
        content[0],
        json!({"type": "file", "file": {"filename": "doc.pdf", "file_data": "data:application/pdf;base64,JVBERi0="}})
    );
    assert_eq!(content[1], json!({"type": "text", "text": "hello"}));
    assert_eq!(
        content[2],
        json!({"type": "file", "file": {"file_id": "file-doc"}})
    );
    expect_losses(
        &losses,
        &[
            ("/messages/0/content/1", LossKind::Approximated),
            ("/messages/0/content/2/source/url", LossKind::Dropped),
        ],
    );
}

#[test]
fn document_context_and_citations_are_reported() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "document", "title": "d.txt", "context": "ctx", "citations": {"enabled": true},
             "source": {"type": "text", "data": "hello"}}
        ]}]),
        json!({}),
    ));
    expect_losses(
        &losses,
        &[
            ("/messages/0/content/0/context", LossKind::Dropped),
            ("/messages/0/content/0/citations", LossKind::Dropped),
        ],
    );
}

#[test]
fn document_content_source_is_flattened() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "document", "title": "c", "source": {"type": "content", "content": [
                {"type": "text", "text": "inside"},
                {"type": "image", "source": {"type": "url", "url": "https://example.com/b.png"}}
            ]}}
        ]}]),
        json!({}),
    ));
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type": "text", "text": "inside"},
            {"type": "image_url", "image_url": {"url": "https://example.com/b.png"}}
        ])
    );
    expect_loss_kind(&losses, LossKind::Reordered);
}

#[test]
fn tool_results_become_tool_messages() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "weather?"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF"}},
                {"type": "tool_use", "id": "toolu_2", "name": "get_weather", "input": {"city": "LA"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "sunny"},
                {"type": "tool_result", "tool_use_id": "toolu_2", "content": [
                    {"type": "text", "text": "a", "cache_control": {"type": "ephemeral"}}
                ], "is_error": true}
            ]}
        ]),
        json!({"tools": [weather_tool()]}),
    ));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(
        messages[2],
        json!({"role": "tool", "tool_call_id": "toolu_1", "content": "sunny"})
    );
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "toolu_2");
    assert_eq!(
        messages[3]["content"],
        json!([{"type": "text", "text": "a", "prompt_cache_breakpoint": {"mode": "explicit"}}])
    );
    expect_losses(
        &losses,
        &[("/messages/2/content/1/is_error", LossKind::Dropped)],
    );
}

#[test]
fn image_only_tool_result_stays_a_valid_tool_message() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "look"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_1", "name": "view", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBOR"}}
                ]}
            ]}
        ]),
        json!({"tools": [{"name": "view", "input_schema": {"type": "object"}}]}),
    ));
    let tool = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert_eq!(tool["content"], "");
    expect_losses(
        &losses,
        &[("/messages/2/content/0/content/0", LossKind::Dropped)],
    );
}

#[test]
fn tool_results_are_moved_before_text() {
    // OpenAI requires tool messages immediately after the assistant tool call;
    // Anthropic allows the tool_result to share a message with other content.
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "weather?"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "text", "text": "note"},
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "sunny"}
            ]}
        ]),
        json!({"tools": [weather_tool()]}),
    ));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[2]["role"], "tool");
    assert_eq!(messages[3], json!({"role": "user", "content": "note"}));
    expect_loss_kind(&losses, LossKind::Reordered);
}

#[test]
fn assistant_thinking_and_tool_use_blocks() {
    let (body, losses) = convert(&minimal(
        json!([
            {"role": "user", "content": "weather?"},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "reason", "signature": "sig=="},
                {"type": "redacted_thinking", "data": "opaque"},
                {"type": "text", "text": "checking"},
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "SF"},
                 "cache_control": {"type": "ephemeral"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "sunny"}
            ]}
        ]),
        json!({"tools": [weather_tool()]}),
    ));
    let assistant = &body["messages"][1];
    assert_eq!(assistant["reasoning_content"], "reason");
    assert_eq!(assistant["content"], "checking");
    assert_eq!(
        assistant["tool_calls"],
        json!([{"id": "toolu_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"SF\"}"}}])
    );
    expect_loss_kind(&losses, LossKind::Dropped);
    expect_no_losses(&losses, &["/messages/1/content/2"]);
}

#[test]
fn tools_map_to_function_tools() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"tools": [
            weather_tool(),
            {"name": "plain", "input_schema": {"type": "object"}},
            {"name": "strict_one", "input_schema": {"type": "object"}, "strict": true},
            {"name": "custom_marked", "input_schema": {"type": "object", "properties": {"q": {"type": "string"}}}, "type": "custom"},
            {"type": "web_search_20260209", "name": "web_search", "max_uses": 2},
            {"type": "bash_20250124", "name": "bash"}
        ]}),
    ));
    let tools = body["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 4);
    assert_eq!(tools[0]["function"]["name"], "get_weather");
    assert_eq!(
        tools[0]["function"]["parameters"]["properties"]["city"]["type"],
        "string"
    );
    assert_eq!(tools[1]["function"]["name"], "plain");
    assert_eq!(
        tools[1]["function"]["parameters"],
        json!({"type": "object"})
    );
    assert_eq!(tools[2]["function"]["strict"], true);
    assert_eq!(tools[3]["function"]["name"], "custom_marked");
    assert_eq!(body["web_search_options"], json!({}));
    expect_losses(
        &losses,
        &[
            ("/tools/4/max_uses", LossKind::Dropped),
            ("/tools/5", LossKind::Dropped),
        ],
    );
}

#[test]
fn tool_metadata_that_has_no_openai_equivalent_is_reported() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"tools": [
            {"name": "f", "input_schema": {"type": "object"},
             "cache_control": {"type": "ephemeral"},
             "allowed_callers": ["direct"],
             "defer_loading": true,
             "eager_input_streaming": true,
             "input_examples": [{"x": 1}]}
        ]}),
    ));
    for field in [
        "cache_control",
        "allowed_callers",
        "defer_loading",
        "eager_input_streaming",
        "input_examples",
    ] {
        expect_losses(
            &losses,
            &[(format!("/tools/0/{field}").as_str(), LossKind::Dropped)],
        );
    }
}

#[test]
fn custom_tool_marker_is_reported() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"tools": [{"name": "f", "type": "custom", "input_schema": {"type": "object"}}]}),
    ));
    expect_losses(&losses, &[("/tools/0/type", LossKind::Dropped)]);
}

#[test]
fn tool_choice_matrix() {
    for (choice, expected, parallel) in [
        (json!({"type": "auto"}), json!("auto"), None),
        (json!({"type": "any"}), json!("required"), None),
        (
            json!({"type": "tool", "name": "get_weather"}),
            json!({"type": "function", "function": {"name": "get_weather"}}),
            None,
        ),
        (json!({"type": "none"}), json!("none"), None),
        (
            json!({"type": "auto", "disable_parallel_tool_use": true}),
            json!("auto"),
            Some(false),
        ),
    ] {
        let (body, losses) = convert(&minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"tools": [weather_tool()], "tool_choice": choice}),
        ));
        assert_eq!(body["tool_choice"], expected, "tool_choice {choice}");
        match parallel {
            Some(value) => assert_eq!(body["parallel_tool_calls"], value),
            None => assert!(
                !body
                    .as_object()
                    .unwrap()
                    .contains_key("parallel_tool_calls")
            ),
        }
        assert!(
            losses.is_empty(),
            "tool_choice {choice}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn thinking_config_maps_to_reasoning_effort() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"thinking": {"type": "disabled"}}),
    ));
    assert_eq!(body["reasoning_effort"], "none");
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "high"}}),
    ));
    assert_eq!(body["reasoning_effort"], "high");
    expect_loss_kind(&losses, LossKind::Dropped);
}

#[test]
fn thinking_budget_and_display_are_reported() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"max_tokens": 5000, "thinking": {"type": "enabled", "budget_tokens": 2048, "display": "summarized"}}),
    ));
    assert!(!body.as_object().unwrap().contains_key("reasoning_effort"));
    expect_loss_for(&losses, "budget_tokens", LossKind::Dropped);
    expect_loss_for(&losses, "display", LossKind::Dropped);
}

#[test]
fn effort_levels_map_directly() {
    for effort in ["low", "medium", "high", "xhigh", "max"] {
        let (body, losses) = convert(&minimal(
            json!([{"role": "user", "content": "hi"}]),
            json!({"output_config": {"effort": effort}}),
        ));
        assert_eq!(body["reasoning_effort"], effort);
        assert!(
            losses.is_empty(),
            "effort {effort}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn structured_output_name_is_synthesized() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"output_config": {"format": {"type": "json_schema", "schema": {"type": "object", "properties": {"x": {"type": "string"}}}}}}),
    ));
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["name"],
        "structured_output"
    );
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["properties"]["x"]["anyOf"][0]["type"],
        "string"
    );
    // OpenAI strict mode requires every property and closed objects.
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["required"],
        json!(["x"])
    );
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["additionalProperties"],
        false
    );
    expect_loss_for(&losses, "name", LossKind::Synthesized);
}

#[test]
fn structured_output_preserves_strict_enforcement() {
    // Anthropic always enforces the schema; OpenAI can express exactly that
    // with `json_schema.strict: true`.
    let (body, _losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}}}),
    ));
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
}

#[test]
fn identity_and_service_tier() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"metadata": {"user_id": "u1", "extra": "x"}, "service_tier": "standard_only"}),
    ));
    assert_eq!(body["user"], "u1");
    assert_eq!(body["service_tier"], "default");
    expect_losses(&losses, &[("/metadata/extra", LossKind::Dropped)]);
}

#[test]
fn stop_sequences_are_limited_to_openai_maximum() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"stop_sequences": ["a", "b", "c", "d", "e"]}),
    ));
    assert_eq!(body["stop"], json!(["a", "b", "c", "d"]));
    expect_losses(&losses, &[("/stop_sequences", LossKind::Approximated)]);
}

#[test]
fn sampling_parameters_are_preserved() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"temperature": 1.5, "top_p": 0.9, "top_k": 40}),
    ));
    assert_eq!(body["temperature"], 1.5);
    assert_eq!(body["top_p"], 0.9);
    assert!(!body.as_object().unwrap().contains_key("top_k"));
    expect_losses(&losses, &[("/top_k", LossKind::Dropped)]);
}

#[test]
fn unsupported_anthropic_fields_are_reported() {
    let (_, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({
            "container": {"id": "c"},
            "mcp_servers": [{"type": "url", "url": "https://x", "name": "m"}],
            "context_management": {"edits": []},
            "diagnostics": {"previous_message_id": null},
            "inference_geo": "us",
            "user_profile_id": "p",
            "workspace_id": "w"
        }),
    ));
    for field in [
        "container",
        "mcp_servers",
        "context_management",
        "diagnostics",
        "inference_geo",
        "user_profile_id",
        "workspace_id",
    ] {
        expect_losses(
            &losses,
            &[(format!("/{field}").as_str(), LossKind::Dropped)],
        );
    }
}

#[test]
fn speed_fast_maps_to_the_openai_fast_tier() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"speed": "fast"}),
    ));
    assert_eq!(body["service_tier"], "fast");
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    // The default `auto` tier does not shadow fast mode.
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"speed": "fast", "service_tier": "auto"}),
    ));
    assert_eq!(body["service_tier"], "fast");
    assert!(losses.is_empty(), "{}", describe_losses(&losses));

    // A non-default tier conflicts with fast mode; speed wins and the tier is
    // reported.
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": "hi"}]),
        json!({"speed": "fast", "service_tier": "standard_only"}),
    ));
    assert_eq!(body["service_tier"], "fast");
    expect_losses(&losses, &[("/service_tier", LossKind::Dropped)]);
}

#[test]
fn search_result_and_unknown_blocks_are_reported() {
    let (body, losses) = convert(&minimal(
        json!([{"role": "user", "content": [
            {"type": "text", "text": "hi"},
            {"type": "search_result", "source": "s", "title": "t", "content": [{"type": "text", "text": "x"}]},
            {"type": "future_block", "value": 1}
        ]}]),
        json!({}),
    ));
    let parts = body["messages"][0]["content"]
        .as_array()
        .expect("content parts");
    assert!(
        parts
            .iter()
            .any(|part| part["type"] == "text" && part["text"] == "x"),
        "search_result text must be flattened into the target request: {body}"
    );
    expect_losses(
        &losses,
        &[
            ("/messages/0/content/1", LossKind::Approximated),
            ("/messages/0/content/2", LossKind::Dropped),
        ],
    );
}

#[test]
fn non_object_tool_input_is_converted() {
    // The official Anthropic `tool_use.input` is an arbitrary JSON value; OpenAI
    // can carry any JSON as the `arguments` string.
    let (body, _losses) = convert_input(
        ANTHROPIC,
        OPENAI,
        &minimal(
            json!([
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t1", "name": "f", "input": [1, 2]}]}
            ]),
            json!({}),
        ),
    );
    assert_eq!(
        body["messages"][1]["tool_calls"][0]["function"]["arguments"],
        "[1,2]"
    );
}

#[test]
fn max_tokens_field_is_configurable() {
    let body = minimal(json!([{"role": "user", "content": "hi"}]), json!({}));
    let (value, _losses) = convert_input_with(ANTHROPIC, OPENAI, &body, &options());
    assert_eq!(value["max_completion_tokens"], 1024);
    assert!(!value.as_object().unwrap().contains_key("max_tokens"));

    let legacy = nazgul::ConversionOptions {
        max_tokens_field: nazgul::MaxTokensField::MaxTokens,
        ..nazgul::ConversionOptions::default()
    };
    let (value, _losses) = convert_input_with(ANTHROPIC, OPENAI, &body, &legacy);
    validate_openai_request(&value);
    assert_eq!(value["max_tokens"], 1024);
    assert!(
        !value
            .as_object()
            .unwrap()
            .contains_key("max_completion_tokens")
    );
}

#[test]
fn malformed_requests_are_rejected() {
    for body in [
        json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]}), // no max_tokens
        json!({"model": "m", "max_tokens": 5, "messages": []}),
        json!({"model": "m", "max_tokens": 5, "messages": [{"role": "tool", "content": "hi"}]}),
        json!({"model": "m", "max_tokens": 5, "messages": [{"role": "user", "content": 5}]}),
        json!({"model": "m", "max_tokens": 5, "messages": [{"role": "user", "content": [{"type": "text"}]}]}),
    ] {
        let error = convert_input_error(ANTHROPIC, OPENAI, &body);
        assert!(
            matches!(error, nazgul::Error::InvalidBody { .. }),
            "{body} should be rejected, got {error}"
        );
    }
}
