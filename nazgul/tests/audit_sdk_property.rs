//! Independent SDK-oracle, metamorphic, property and fuzz audit for nazgul.
//!
//! Written by Auditor C. It validates nazgul's conversions against the structural
//! requirements distilled from the official `anthropic` 2.14.0 and `openai` 3.59.0
//! Python SDK models (see the audit report), then exercises round-trip,
//! chunking-invariance, loss-invariant and fuzz properties.
//!
//! Tests whose names start with `sdk_` encode SDK-oracle expectations. The
//! `FINDING` comments record the audit finding ids for traceability; all of
//! these tests now pass as regression tests for the fixes.

#[path = "support/audit_sdk.rs"]
mod audit_sdk;
mod support;

use audit_sdk::*;
use nazgul::{
    ConversionOptions, Direction, Error, Format, LossKind, MaxTokensField, ReasoningReplay,
    StreamConverter, StreamUsage, ThinkingField, TimestampPolicy,
};
use serde_json::{Value, json};
use support::{has_loss, options};

fn text_blocks(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .map(|block| block["text"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------- identity

#[test]
fn identity_pass_through_is_byte_verbatim() {
    let json_body =
        "{ \"model\" : \"m\",\n  \"messages\" : [ {\"role\":\"user\",\"content\":\"hi\"} ] }";
    for format in [O, A] {
        for direction in [IN, OUT] {
            let output = conv(direction, format, format, json_body);
            assert_eq!(output.body, json_body, "identity must not rewrite bytes");
            assert!(output.losses.is_empty(), "identity must not report losses");
            assert!(!output.is_stream);
        }
    }

    let stream_body = "event: message_start\n: keepalive\ndata: {\"type\":\"message_start\"}\n\n";
    let output = conv(OUT, A, A, stream_body);
    assert_eq!(output.body, stream_body);
    assert!(
        output.is_stream,
        "SSE identity must be detected as a stream"
    );

    // Same-format conversion never parses, even in the input direction.
    let output = conv(IN, O, O, "not json at all");
    assert_eq!(output.body, "not json at all");
    assert!(!output.is_stream);
}

#[test]
fn invalid_inputs_are_typed_errors() {
    for direction in [IN, OUT] {
        assert!(matches!(
            nazgul::convert(direction, O, A, ""),
            Err(Error::InvalidBody { .. })
        ));
        assert!(matches!(
            nazgul::convert(direction, A, O, "   \n\t "),
            Err(Error::InvalidBody { .. })
        ));
    }
    assert!(matches!(
        nazgul::convert(IN, O, A, "{not json"),
        Err(Error::Json { .. })
    ));
    assert!(matches!(
        nazgul::convert(IN, O, A, "{\"messages\":[]}"),
        Err(Error::InvalidBody { .. })
    ));
    assert!(matches!(
        nazgul::convert(IN, O, A, "{\"model\":\"m\"}"),
        Err(Error::InvalidBody { .. })
    ));
    assert!(matches!(
        nazgul::convert(
            IN,
            O,
            A,
            "{\"model\":\"m\",\"messages\":[{\"role\":\"bogus\",\"content\":\"x\"}]}"
        ),
        Err(Error::InvalidBody { .. })
    ));
    assert!(matches!(
        nazgul::convert(
            IN,
            O,
            A,
            "{\"model\":\"m\",\"messages\":[{\"role\":\"user\",\"content\":\"x\"}],\"stop\":[\"a\",\"b\",\"c\",\"d\",\"e\"]}"
        ),
        Err(Error::InvalidBody { .. })
    ));
    assert!(matches!(
        nazgul::convert(
            IN,
            A,
            O,
            "{\"model\":\"m\",\"messages\":[{\"role\":\"user\",\"content\":\"x\"}]}"
        ),
        Err(Error::InvalidBody { .. })
    ));

    assert!(matches!(
        StreamConverter::new(IN, O, A, options()),
        Err(Error::Unsupported { .. })
    ));
    assert!(matches!(
        StreamConverter::new(OUT, O, O, options()),
        Err(Error::Unsupported { .. })
    ));

    let mut converter = StreamConverter::new(OUT, A, O, options()).unwrap();
    let mut output = converter
        .push(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n")
        .unwrap();
    output.push_str(&converter.finish().unwrap());
    assert!(!output.is_empty());
    assert_eq!(converter.finish().unwrap(), "", "finish is idempotent");
    assert!(matches!(
        converter.push(b"data: {}\n\n"),
        Err(Error::InvalidSse(_))
    ));

    let mut empty = StreamConverter::new(OUT, A, O, options()).unwrap();
    assert!(matches!(empty.finish(), Err(Error::InvalidSse(_))));

    assert!(matches!(
        nazgul::convert(OUT, O, A, "data: [DONE]\n\n"),
        Err(Error::InvalidSse(_))
    ));
    assert!(matches!(
        nazgul::convert(
            OUT,
            A,
            O,
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n"
        ),
        Err(Error::InvalidBody { .. })
    ));
}

// ------------------------------------------------------------- round trips

#[test]
fn openai_request_lossless_roundtrip_shared_fields() {
    let source = json!({
        "model": "m",
        "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": "a", "tool_calls": [
                {"id": "call_1", "type": "function",
                 "function": {"name": "f", "arguments": "{\"x\":1}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "r"}
        ],
        "max_completion_tokens": 100,
        "temperature": 0.4,
        "top_p": 0.9,
        "stop": ["END"],
        "tools": [{"type": "function", "function": {
            "name": "f", "description": "d",
            "parameters": {"type": "object", "properties": {"x": {"type": "integer"}}}
        }}],
        "tool_choice": "required",
        "user": "u1"
    });
    let forward = conv_json(IN, O, A, &source);
    assert!(
        forward.losses.is_empty(),
        "fully shared OpenAI request must be lossless, got {:#?}",
        forward.losses
    );
    assert_loss_bounds(&forward.losses, "o->a request");
    let anthropic = parse_out(&forward);
    check_request_shape(A, &anthropic).unwrap();

    assert_eq!(anthropic["max_tokens"], 100);
    assert_eq!(
        anthropic["system"],
        json!([{"type": "text", "text": "sys"}])
    );
    assert_eq!(anthropic["tool_choice"], json!({"type": "any"}));
    assert_eq!(anthropic["stop_sequences"], json!(["END"]));
    assert_eq!(anthropic["metadata"], json!({"user_id": "u1"}));
    assert_eq!(anthropic["tools"][0]["name"], "f");
    assert_eq!(anthropic["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(anthropic["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(
        anthropic["messages"][1]["content"][1]["input"],
        json!({"x": 1})
    );
    assert_eq!(
        anthropic["messages"][2]["content"][0]["tool_use_id"],
        "call_1"
    );

    let reverse = conv_json(IN, A, O, &anthropic);
    assert!(
        reverse.losses.is_empty(),
        "round trip must stay lossless, got {:#?}",
        reverse.losses
    );
    let round = parse_out(&reverse);
    check_request_shape(O, &round).unwrap();
    assert_eq!(round["model"], "m");
    assert_eq!(round["max_completion_tokens"], 100);
    assert_eq!(round["temperature"], 0.4);
    assert_eq!(round["top_p"], 0.9);
    assert_eq!(round["stop"], json!(["END"]));
    assert_eq!(round["tool_choice"], "required");
    assert_eq!(round["user"], "u1");
    assert_eq!(round["messages"][0]["role"], "system");
    assert_eq!(round["messages"][0]["content"], "sys");
    assert_eq!(round["messages"][1]["content"], "q");
    assert_eq!(round["messages"][2]["content"], "a");
    assert_eq!(round["messages"][2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        round["messages"][2]["tool_calls"][0]["function"]["name"],
        "f"
    );
    assert_eq!(
        round["messages"][2]["tool_calls"][0]["function"]["arguments"],
        "{\"x\":1}"
    );
    assert_eq!(round["messages"][3]["role"], "tool");
    assert_eq!(round["messages"][3]["tool_call_id"], "call_1");
    assert_eq!(round["messages"][3]["content"], "r");
}

#[test]
fn anthropic_request_lossless_roundtrip_shared_fields() {
    let source = json!({
        "model": "m",
        "max_tokens": 100,
        "system": "sys",
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "a"},
                {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"x": 1}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "r"}
            ]}
        ],
        "tools": [{"name": "f", "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "tool", "name": "f"},
        "temperature": 0.4,
        "top_p": 0.9,
        "stop_sequences": ["END"],
        "metadata": {"user_id": "u1"},
        "output_config": {"effort": "high"}
    });
    let forward = conv_json(IN, A, O, &source);
    assert!(
        forward.losses.is_empty(),
        "fully shared Anthropic request must be lossless, got {:#?}",
        forward.losses
    );
    let openai = parse_out(&forward);
    check_request_shape(O, &openai).unwrap();

    assert_eq!(openai["max_completion_tokens"], 100);
    assert_eq!(openai["temperature"], 0.4);
    assert_eq!(openai["top_p"], 0.9);
    assert_eq!(openai["stop"], json!(["END"]));
    assert_eq!(openai["user"], "u1");
    assert_eq!(openai["reasoning_effort"], "high");
    assert_eq!(
        openai["tool_choice"],
        json!({"type": "function", "function": {"name": "f"}})
    );
    assert_eq!(openai["messages"][0]["role"], "system");
    assert_eq!(openai["messages"][0]["content"], "sys");
    assert_eq!(openai["messages"][2]["tool_calls"][0]["id"], "toolu_1");
    assert_eq!(
        openai["messages"][2]["tool_calls"][0]["function"]["arguments"],
        "{\"x\":1}"
    );
    assert_eq!(openai["messages"][3]["role"], "tool");
    assert_eq!(openai["messages"][3]["tool_call_id"], "toolu_1");

    let reverse = conv_json(IN, O, A, &openai);
    assert!(
        reverse.losses.is_empty(),
        "round trip must stay lossless, got {:#?}",
        reverse.losses
    );
    let round = parse_out(&reverse);
    check_request_shape(A, &round).unwrap();
    assert_eq!(round["max_tokens"], 100);
    assert_eq!(round["system"], json!([{"type": "text", "text": "sys"}]));
    assert_eq!(round["metadata"], json!({"user_id": "u1"}));
    assert_eq!(round["output_config"], json!({"effort": "high"}));
    assert_eq!(round["tool_choice"], json!({"type": "tool", "name": "f"}));
    assert_eq!(round["stop_sequences"], json!(["END"]));
    assert_eq!(round["messages"][1]["content"][1]["type"], "tool_use");
    assert_eq!(round["messages"][1]["content"][1]["input"], json!({"x": 1}));
    assert_eq!(round["messages"][2]["content"][0]["tool_use_id"], "toolu_1");
}

#[test]
fn openai_response_lossless_roundtrip_shared_fields() {
    let source = json!({
        "id": "c1",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": "m",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "hello",
                "tool_calls": [{"id": "call_1", "type": "function",
                    "function": {"name": "f", "arguments": "{\"x\":1}"}}]
            },
            "finish_reason": "tool_calls",
            "logprobs": null
        }],
        "usage": {
            "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 2}
        }
    });
    let forward = conv_json(OUT, O, A, &source);
    assert_eq!(
        forward.losses.len(),
        1,
        "only the OpenAI `created` timestamp is unrepresentable: {:#?}",
        forward.losses
    );
    assert_has_loss(
        &forward.losses,
        "/created",
        LossKind::Dropped,
        "o->a response",
    );
    let anthropic = parse_out(&forward);
    check_response_shape(A, &anthropic).unwrap();

    assert_eq!(anthropic["stop_reason"], "tool_use");
    assert_eq!(anthropic["stop_sequence"], Value::Null);
    assert_eq!(
        anthropic["usage"],
        json!({
            "input_tokens": 8, "output_tokens": 5,
            "cache_read_input_tokens": 2
        })
    );
    assert_eq!(text_blocks(&anthropic["content"]), vec!["hello"]);
    assert_eq!(anthropic["content"][1]["type"], "tool_use");
    assert_eq!(anthropic["content"][1]["id"], "call_1");
    assert_eq!(anthropic["content"][1]["input"], json!({"x": 1}));

    let reverse = conv_json(OUT, A, O, &anthropic);
    assert_eq!(
        reverse.losses.len(),
        1,
        "only the synthesized `created` is new: {:#?}",
        reverse.losses
    );
    assert_has_loss(
        &reverse.losses,
        "/created",
        LossKind::Synthesized,
        "a->o response",
    );
    let round = parse_out(&reverse);
    check_response_shape(O, &round).unwrap();
    assert_eq!(round["id"], "c1");
    assert_eq!(round["model"], "m");
    assert_eq!(round["choices"][0]["message"]["content"], "hello");
    assert_eq!(
        round["choices"][0]["message"]["tool_calls"][0]["id"],
        "call_1"
    );
    assert_eq!(
        round["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"x\":1}"
    );
    assert_eq!(round["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        round["usage"],
        json!({
            "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 2}
        })
    );
}

#[test]
fn anthropic_response_lossless_roundtrip_shared_fields() {
    let source = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "m",
        "content": [
            {"type": "text", "text": "hello"},
            {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"x": 1}}
        ],
        "stop_reason": "tool_use",
        "stop_sequence": null,
        "usage": {"input_tokens": 12, "output_tokens": 7, "cache_read_input_tokens": 3}
    });
    let forward = conv_json(OUT, A, O, &source);
    assert_eq!(
        forward.losses.len(),
        1,
        "only synthesized `created`: {:#?}",
        forward.losses
    );
    assert_has_loss(
        &forward.losses,
        "/created",
        LossKind::Synthesized,
        "a->o response",
    );
    let openai = parse_out(&forward);
    check_response_shape(O, &openai).unwrap();

    assert_eq!(openai["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(openai["choices"][0]["message"]["content"], "hello");
    assert_eq!(
        openai["choices"][0]["message"]["tool_calls"][0]["id"],
        "toolu_1"
    );
    assert_eq!(
        openai["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"x\":1}"
    );
    assert_eq!(
        openai["usage"],
        json!({
            "prompt_tokens": 15, "completion_tokens": 7, "total_tokens": 22,
            "prompt_tokens_details": {"cached_tokens": 3}
        })
    );

    let reverse = conv_json(OUT, O, A, &openai);
    assert_eq!(
        reverse.losses.len(),
        1,
        "only dropped `created`: {:#?}",
        reverse.losses
    );
    assert_has_loss(
        &reverse.losses,
        "/created",
        LossKind::Dropped,
        "o->a response",
    );
    let round = parse_out(&reverse);
    check_response_shape(A, &round).unwrap();
    assert_eq!(round["id"], "msg_1");
    assert_eq!(round["stop_reason"], "tool_use");
    assert_eq!(
        round["usage"],
        json!({
            "input_tokens": 12, "output_tokens": 7, "cache_read_input_tokens": 3
        })
    );
    assert_eq!(text_blocks(&round["content"]), vec!["hello"]);
    assert_eq!(round["content"][1]["id"], "toolu_1");
    assert_eq!(round["content"][1]["input"], json!({"x": 1}));
}

// -------------------------------------------------------- loss reporting

struct LossCase {
    label: &'static str,
    direction: Direction,
    from: Format,
    to: Format,
    body: Value,
    expected: Vec<(&'static str, LossKind)>,
}

fn loss_cases() -> Vec<LossCase> {
    let o_user = |extra: Value| {
        let mut body =
            json!({"model": "m", "max_tokens": 10, "messages": [{"role": "user", "content": "q"}]});
        if let Value::Object(map) = extra {
            body.as_object_mut().unwrap().extend(map);
        }
        body
    };
    let a_user = |extra: Value| {
        let mut body =
            json!({"model": "m", "max_tokens": 10, "messages": [{"role": "user", "content": "q"}]});
        if let Value::Object(map) = extra {
            body.as_object_mut().unwrap().extend(map);
        }
        body
    };
    let mut cases = vec![
        LossCase {
            label: "store",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"store": true})),
            expected: vec![("/store", LossKind::Dropped)],
        },
        LossCase {
            label: "logprobs",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"logprobs": true})),
            expected: vec![("/logprobs", LossKind::Dropped)],
        },
        LossCase {
            label: "top_logprobs",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"logprobs": true, "top_logprobs": 3})),
            expected: vec![("/top_logprobs", LossKind::Dropped)],
        },
        LossCase {
            label: "n",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"n": 2})),
            expected: vec![("/n", LossKind::Dropped)],
        },
        LossCase {
            label: "seed",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"seed": 7})),
            expected: vec![("/seed", LossKind::Dropped)],
        },
        LossCase {
            label: "prediction",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"prediction": {"type": "content", "content": "x"}})),
            expected: vec![("/prediction", LossKind::Dropped)],
        },
        LossCase {
            label: "audio+modalities",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"audio": {"format": "wav", "voice": "alloy"}, "modalities": ["text", "audio"]}),
            ),
            expected: vec![
                ("/audio", LossKind::Dropped),
                ("/modalities", LossKind::Dropped),
            ],
        },
        LossCase {
            label: "frequency_penalty",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"frequency_penalty": 0.5})),
            expected: vec![("/frequency_penalty", LossKind::Dropped)],
        },
        LossCase {
            label: "presence_penalty",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"presence_penalty": 0.5})),
            expected: vec![("/presence_penalty", LossKind::Dropped)],
        },
        LossCase {
            label: "logit_bias",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"logit_bias": {"1": 2}})),
            expected: vec![("/logit_bias", LossKind::Dropped)],
        },
        LossCase {
            label: "safety_identifier",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"safety_identifier": "s"})),
            expected: vec![("/safety_identifier", LossKind::Dropped)],
        },
        LossCase {
            label: "prompt_cache_key",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"prompt_cache_key": "k"})),
            expected: vec![("/prompt_cache_key", LossKind::Dropped)],
        },
        LossCase {
            label: "web_search_options",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"web_search_options": {}})),
            expected: vec![("/web_search_options", LossKind::Dropped)],
        },
        LossCase {
            label: "verbosity",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"verbosity": "low"})),
            expected: vec![("/verbosity", LossKind::Dropped)],
        },
        LossCase {
            label: "both max tokens",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"max_completion_tokens": 11})),
            expected: vec![("/max_tokens", LossKind::Dropped)],
        },
        LossCase {
            label: "temperature clamp",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"temperature": 1.5})),
            expected: vec![("/temperature", LossKind::Approximated)],
        },
        LossCase {
            label: "service tier flex",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"service_tier": "flex"})),
            expected: vec![("/service_tier", LossKind::Approximated)],
        },
        LossCase {
            label: "explicit cache",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"prompt_cache_options": {"mode": "explicit", "ttl": "30m"}})),
            expected: vec![("/prompt_cache_options/ttl", LossKind::Approximated)],
        },
        LossCase {
            label: "stream obfuscation",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"stream": true, "stream_options": {"include_obfuscation": true}})),
            expected: vec![("/stream_options/include_obfuscation", LossKind::Dropped)],
        },
        LossCase {
            label: "response format name",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"response_format": {"type": "json_schema", "json_schema": {"name": "n", "description": "d", "schema": {"type": "object"}}}}),
            ),
            expected: vec![
                ("/response_format/json_schema/name", LossKind::Dropped),
                (
                    "/response_format/json_schema/description",
                    LossKind::Dropped,
                ),
            ],
        },
        LossCase {
            label: "response format strict false",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"response_format": {"type": "json_schema", "json_schema": {"name": "n", "schema": {"type": "object"}, "strict": false}}}),
            ),
            expected: vec![(
                "/response_format/json_schema/strict",
                LossKind::Approximated,
            )],
        },
        LossCase {
            label: "reasoning minimal",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"reasoning_effort": "minimal"})),
            expected: vec![("/reasoning_effort", LossKind::Approximated)],
        },
        LossCase {
            label: "legacy functions",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"functions": [{"name": "f"}]})),
            expected: vec![("/functions", LossKind::Approximated)],
        },
        LossCase {
            label: "legacy function_call",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"function_call": "auto"})),
            expected: vec![("/function_call", LossKind::Approximated)],
        },
        LossCase {
            label: "custom tool format",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"tools": [{"type": "custom", "custom": {"name": "c", "format": {"type": "text"}}}]}),
            ),
            expected: vec![("/tools/0/custom/format", LossKind::Dropped)],
        },
        LossCase {
            label: "unknown request field",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"custom_x": {"a": 1}})),
            expected: vec![("/custom_x", LossKind::Dropped)],
        },
        LossCase {
            label: "message name",
            direction: IN,
            from: O,
            to: A,
            body: o_user(json!({"messages": [{"role": "user", "content": "q", "name": "bob"}]})),
            expected: vec![("/messages/0/name", LossKind::Dropped)],
        },
        LossCase {
            label: "image detail",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"messages": [{"role": "user", "content": [{"type": "text", "text": "x"}, {"type": "image_url", "image_url": {"url": "https://e.com/a.png", "detail": "high"}}]}]}),
            ),
            expected: vec![("/messages/0/content/1/image_url/detail", LossKind::Dropped)],
        },
        LossCase {
            label: "assistant audio",
            direction: IN,
            from: O,
            to: A,
            body: o_user(
                json!({"messages": [{"role": "user", "content": "q"}, {"role": "assistant", "content": "a", "audio": {"id": "audio_1"}}]}),
            ),
            expected: vec![("/messages/1/audio", LossKind::Dropped)],
        },
        // Anthropic -> OpenAI request losses.
        LossCase {
            label: "top_k",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"top_k": 5})),
            expected: vec![("/top_k", LossKind::Dropped)],
        },
        LossCase {
            label: "thinking enabled",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"thinking": {"type": "enabled", "budget_tokens": 1024}})),
            expected: vec![
                ("/thinking/type", LossKind::Dropped),
                ("/thinking/budget_tokens", LossKind::Dropped),
            ],
        },
        LossCase {
            label: "thinking display",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"thinking": {"type": "disabled", "display": "omitted"}})),
            expected: vec![("/thinking/display", LossKind::Dropped)],
        },
        LossCase {
            label: "metadata extra",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"metadata": {"user_id": "u", "extra": "x"}})),
            expected: vec![("/metadata/extra", LossKind::Dropped)],
        },
        LossCase {
            label: "container",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"container": "c1"})),
            expected: vec![("/container", LossKind::Dropped)],
        },
        LossCase {
            label: "mcp_servers",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"mcp_servers": []})),
            expected: vec![("/mcp_servers", LossKind::Dropped)],
        },
        LossCase {
            label: "context_management",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"context_management": {"edits": []}})),
            expected: vec![("/context_management", LossKind::Dropped)],
        },
        LossCase {
            label: "diagnostics",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"diagnostics": {"previous_message_id": "x"}})),
            expected: vec![("/diagnostics", LossKind::Dropped)],
        },
        LossCase {
            label: "inference_geo",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"inference_geo": "us"})),
            expected: vec![("/inference_geo", LossKind::Dropped)],
        },
        LossCase {
            label: "user_profile_id",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"user_profile_id": "up"})),
            expected: vec![("/user_profile_id", LossKind::Dropped)],
        },
        LossCase {
            label: "workspace_id",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"workspace_id": "ws"})),
            expected: vec![("/workspace_id", LossKind::Dropped)],
        },
        LossCase {
            label: "cache 5m",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"cache_control": {"type": "ephemeral", "ttl": "5m"}})),
            expected: vec![
                ("/cache_control/ttl", LossKind::Approximated),
                ("/cache_control", LossKind::Approximated),
            ],
        },
        LossCase {
            label: "stop sequences truncate",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"stop_sequences": ["a", "b", "c", "d", "e", "f"]})),
            expected: vec![("/stop_sequences", LossKind::Approximated)],
        },
        LossCase {
            label: "tool cache control",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"tools": [{"name": "f", "input_schema": {"type": "object"}, "cache_control": {"type": "ephemeral"}}]}),
            ),
            expected: vec![("/tools/0/cache_control", LossKind::Dropped)],
        },
        LossCase {
            label: "tool type marker",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"tools": [{"type": "custom", "name": "f", "input_schema": {"type": "object"}}]}),
            ),
            expected: vec![("/tools/0/type", LossKind::Dropped)],
        },
        LossCase {
            label: "server tool",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"tools": [{"type": "web_search_20250305", "name": "web_search"}]})),
            expected: vec![("/tools/0", LossKind::Dropped)],
        },
        LossCase {
            label: "system image",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"system": [{"type": "image", "source": {"type": "url", "url": "https://e.com/a.png"}}]}),
            ),
            expected: vec![("/system/0", LossKind::Dropped)],
        },
        LossCase {
            label: "assistant image",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": "q"}, {"role": "assistant", "content": [{"type": "image", "source": {"type": "url", "url": "https://e.com/a.png"}}]}]}),
            ),
            expected: vec![("/messages/1/content/0", LossKind::Dropped)],
        },
        LossCase {
            label: "user tool_use",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {}}]}]}),
            ),
            expected: vec![("/messages/0/content/0", LossKind::Dropped)],
        },
        LossCase {
            label: "document url",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": [{"type": "document", "source": {"type": "url", "url": "https://e.com/d.pdf"}}]}]}),
            ),
            expected: vec![("/messages/0/content/0/source/url", LossKind::Dropped)],
        },
        LossCase {
            label: "document context",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": [{"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": "x"}, "context": "c"}]}]}),
            ),
            expected: vec![("/messages/0/content/0/context", LossKind::Dropped)],
        },
        LossCase {
            label: "document citations",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": [{"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": "x"}, "citations": {"enabled": true}}]}]}),
            ),
            expected: vec![("/messages/0/content/0/citations", LossKind::Dropped)],
        },
        LossCase {
            label: "image transformations",
            direction: IN,
            from: A,
            to: O,
            body: a_user(
                json!({"messages": [{"role": "user", "content": [{"type": "image", "source": {"type": "url", "url": "https://e.com/a.png"}, "transformations": {"x": 1}}]}]}),
            ),
            expected: vec![("/messages/0/content/0/transformations", LossKind::Dropped)],
        },
        LossCase {
            label: "tool_result extras",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "f", "input": {}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "r", "is_error": true, "cache_control": {"type": "ephemeral"}, "toolset_name": "s"}]}
            ]})),
            expected: vec![
                ("/messages/2/content/0/is_error", LossKind::Dropped),
                ("/messages/2/content/0/cache_control", LossKind::Dropped),
                ("/messages/2/content/0/toolset_name", LossKind::Dropped),
            ],
        },
        LossCase {
            label: "thinking signature",
            direction: IN,
            from: A,
            to: O,
            body: a_user(json!({"messages": [
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": [{"type": "thinking", "thinking": "t", "signature": "sig"}, {"type": "text", "text": "a"}]}
            ]})),
            expected: vec![("/messages/1/content/0/signature", LossKind::Dropped)],
        },
        // OpenAI -> Anthropic response losses.
        LossCase {
            label: "response created",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}]}),
            expected: vec![("/created", LossKind::Dropped)],
        },
        LossCase {
            label: "response fingerprint",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "system_fingerprint": "fp", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}]}),
            expected: vec![("/system_fingerprint", LossKind::Dropped)],
        },
        LossCase {
            label: "response metadata",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "metadata": {"a": "b"}, "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}]}),
            expected: vec![("/metadata", LossKind::Dropped)],
        },
        LossCase {
            label: "response moderation",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "moderation": {"flagged": false}, "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}]}),
            expected: vec![("/moderation", LossKind::Dropped)],
        },
        LossCase {
            label: "response logprobs",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop", "logprobs": {"content": []}}]}),
            expected: vec![("/choices/0/logprobs", LossKind::Dropped)],
        },
        LossCase {
            label: "response annotations",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x", "annotations": [{"type": "url_citation", "url_citation": {"url": "https://e.com", "title": "E", "start_index": 0, "end_index": 1}}]}, "finish_reason": "stop"}]}),
            expected: vec![("/choices/0/message/annotations", LossKind::Dropped)],
        },
        LossCase {
            label: "response audio",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": null, "audio": {"id": "a", "data": "AAAA", "expires_at": 1, "transcript": "t"}}, "finish_reason": "stop"}]}),
            expected: vec![("/choices/0/message/audio", LossKind::Dropped)],
        },
        LossCase {
            label: "response multiple choices",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [
                {"index": 0, "message": {"role": "assistant", "content": "a"}, "finish_reason": "stop"},
                {"index": 1, "message": {"role": "assistant", "content": "b"}, "finish_reason": "stop"}
            ]}),
            expected: vec![("/choices/1", LossKind::Dropped)],
        },
        LossCase {
            label: "response usage text/image",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15, "prompt_tokens_details": {"text_tokens": 3, "image_tokens": 4}, "completion_tokens_details": {"text_tokens": 2}}}),
            expected: vec![
                (
                    "/usage/prompt_tokens_details/text_tokens",
                    LossKind::Dropped,
                ),
                (
                    "/usage/prompt_tokens_details/image_tokens",
                    LossKind::Dropped,
                ),
                (
                    "/usage/completion_tokens_details/text_tokens",
                    LossKind::Dropped,
                ),
            ],
        },
        LossCase {
            label: "response finish function_call",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": null, "function_call": {"name": "f", "arguments": "{}"}}, "finish_reason": "function_call"}]}),
            expected: vec![
                ("/choices/0/finish_reason", LossKind::Approximated),
                ("/choices/0/message/function_call", LossKind::Approximated),
            ],
        },
        LossCase {
            label: "response message role",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "user", "content": "x"}, "finish_reason": "stop"}]}),
            expected: vec![("/choices/0/message/role", LossKind::Approximated)],
        },
        LossCase {
            label: "response unknown finish",
            direction: OUT,
            from: O,
            to: A,
            body: json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "mystery"}]}),
            expected: vec![
                ("/choices/0/finish_reason", LossKind::Dropped),
                ("/choices/0/finish_reason", LossKind::Approximated),
            ],
        },
        // Anthropic -> OpenAI response losses.
        LossCase {
            label: "response redacted",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "redacted_thinking", "data": "E"}, {"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/content/0", LossKind::Dropped)],
        },
        LossCase {
            label: "response thinking signature",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "thinking", "thinking": "t", "signature": "sig"}, {"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/content/0/signature", LossKind::Dropped)],
        },
        LossCase {
            label: "response server tool",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "server_tool_use", "id": "s", "name": "web_search", "input": {}}, {"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/content/0", LossKind::Dropped)],
        },
        LossCase {
            label: "response stop_sequence",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": "END", "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/stop_sequence", LossKind::Dropped)],
        },
        LossCase {
            label: "response pause_turn",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "pause_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/stop_reason", LossKind::Approximated)],
        },
        LossCase {
            label: "response refusal stop",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "refusal", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/stop_reason", LossKind::Approximated)],
        },
        LossCase {
            label: "response usage cache_creation",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1, "cache_creation": {"ephemeral_5m_input_tokens": 2, "ephemeral_1h_input_tokens": 3}, "server_tool_use": {"web_search_requests": 1, "web_fetch_requests": 1}, "speed": "fast"}}),
            expected: vec![
                ("/usage/cache_creation", LossKind::Dropped),
                ("/usage/server_tool_use", LossKind::Dropped),
                ("/usage/speed", LossKind::Dropped),
            ],
        },
        LossCase {
            label: "response multiple text",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "one "}, {"type": "text", "text": "two"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/content", LossKind::Approximated)],
        },
        LossCase {
            label: "response multiple thinking",
            direction: OUT,
            from: A,
            to: O,
            body: json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "thinking", "thinking": "a", "signature": "s"}, {"type": "thinking", "thinking": "b", "signature": "s"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
            expected: vec![("/content", LossKind::Approximated)],
        },
    ];
    // Keep the table ordered for readable failures.
    cases.sort_by_key(|case| case.label);
    cases
}

#[test]
fn non_shared_fields_produce_expected_losses() {
    let mut failures = Vec::new();
    for case in loss_cases() {
        let output = conv_json(case.direction, case.from, case.to, &case.body);
        for (path, kind) in &case.expected {
            if !has_loss(&output.losses, path, *kind) {
                failures.push(format!(
                    "{}: missing {kind:?} loss at {path}; got {:#?}",
                    case.label, output.losses
                ));
            }
        }
        assert_loss_bounds(&output.losses, case.label);
        let source = case.body.clone();
        let bad: Vec<_> = output
            .losses
            .iter()
            .filter(|loss| loss.kind != LossKind::Synthesized)
            .filter(|loss| !pointer_resolves(&source, &loss.path))
            .map(|loss| (loss.path.clone(), loss.kind, loss.description.clone()))
            .collect();
        if !bad.is_empty() {
            failures.push(format!(
                "{}: source-relative paths not resolved: {bad:#?}",
                case.label
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "loss reporting failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn loss_kinds_are_accurate() {
    // Synthesized: Anthropic requires max_tokens.
    let output = conv_json(
        IN,
        O,
        A,
        &json!({"model": "m", "messages": [{"role": "user", "content": "q"}]}),
    );
    assert_has_loss(
        &output.losses,
        "/max_tokens",
        LossKind::Synthesized,
        "missing max_tokens",
    );

    // Synthesized: OpenAI requires `created`.
    let output = conv_json(
        OUT,
        A,
        O,
        &json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}),
    );
    assert_has_loss(
        &output.losses,
        "/created",
        LossKind::Synthesized,
        "missing created",
    );

    // Approximated: clamping a value.
    let output = conv_json(
        IN,
        O,
        A,
        &json!({"model": "m", "messages": [{"role": "user", "content": "q"}], "temperature": 1.9, "max_tokens": 1}),
    );
    assert_has_loss(
        &output.losses,
        "/temperature",
        LossKind::Approximated,
        "temperature clamp",
    );

    // Invalid: a value was replaced.
    let output = conv_json(
        IN,
        O,
        A,
        &json!({"model": "m", "max_tokens": 1, "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "call.1", "type": "function", "function": {"name": "f", "arguments": "{}"}}]}
        ]}),
    );
    assert_has_loss(
        &output.losses,
        "/messages/1/tool_calls/0/id",
        LossKind::Invalid,
        "tool id sanitization",
    );

    // Reordered: OpenAI requires tool results before user content.
    let output = conv_json(
        IN,
        A,
        O,
        &json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
            {"type": "text", "text": "first"},
            {"type": "tool_result", "tool_use_id": "t", "content": "r"}
        ]}]}),
    );
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Reordered),
        "text before tool_result must be reported as Reordered: {:#?}",
        output.losses
    );

    // Dropped: an extension field with no target representation.
    let output = conv_json(
        IN,
        O,
        A,
        &json!({"model": "m", "messages": [{"role": "user", "content": "q"}], "max_tokens": 1, "custom_x": 1}),
    );
    assert_has_loss(
        &output.losses,
        "/custom_x",
        LossKind::Dropped,
        "unknown field",
    );
}

// -------------------------------------------------------------- streams

const ANTHROPIC_RICH_STREAM: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_rich\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":11,\"output_tokens\":0,\"cache_read_input_tokens\":2}}}\n\n",
    "event: ping\n",
    "data: {\"type\":\"ping\"}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"réfléchi 👋\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_1\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"héllo 世界\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":{}}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"text\\\":\\\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"日本語\\\"}\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":9}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n"
);

const OPENAI_RICH_STREAM: &str = concat!(
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"réfléchi 👋\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"héllo 世界\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"\"}}]},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"text\\\":\\\"\"}}]},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"日本語\\\"}\"}}]},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\",\"logprobs\":null}],\"usage\":null}\n\n",
    "data: {\"id\":\"chatcmpl-rich\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":9,\"total_tokens\":20}}\n\n"
);

#[test]
fn stream_chunking_is_invariant() {
    let mut failures = Vec::new();
    for (from, to, input) in [
        (A, O, ANTHROPIC_RICH_STREAM),
        (O, A, OPENAI_RICH_STREAM),
        (A, O, ANTHROPIC_RICH_STREAM.trim_end_matches('\n')),
        (O, A, OPENAI_RICH_STREAM.trim_end_matches('\n')),
    ] {
        let baseline = convert_stream(from, to, input, input.len().max(1), &options())
            .unwrap_or_else(|error| panic!("baseline stream failed: {error}"));
        check_stream_shape(to, &baseline.0).unwrap();
        let baseline_losses = loss_set(&baseline.1);
        let mut chunk_sizes = vec![1, 2, 3, 5, 7, 13, 64];
        chunk_sizes.retain(|size| *size < input.len().max(2));
        for size in chunk_sizes {
            let candidate = convert_stream(from, to, input, size, &options())
                .unwrap_or_else(|error| panic!("chunk size {size} failed: {error}"));
            if candidate.0 != baseline.0 {
                failures.push(format!(
                    "{from:?}->{to:?} size {size}: output differs\n--- baseline ---\n{}\n--- candidate ---\n{}",
                    baseline.0, candidate.0
                ));
            }
            if loss_set(&candidate.1) != baseline_losses {
                failures.push(format!(
                    "{from:?}->{to:?} size {size}: losses differ\n{:#?}\nvs\n{:#?}",
                    baseline.1, candidate.1
                ));
            }
        }
        // Every two-part split, including splits inside multi-byte UTF-8.
        let bytes = input.as_bytes();
        for split in (0..=bytes.len()).step_by(1) {
            let parts = [&bytes[..split], &bytes[split..]];
            let candidate = convert_stream_parts(from, to, &parts, &options())
                .unwrap_or_else(|error| panic!("split at {split} failed: {error}"));
            if candidate.0 != baseline.0 {
                failures.push(format!("{from:?}->{to:?}: output differs at split {split}"));
                break;
            }
        }
        // CRLF framing must normalize to the same target bytes.
        if input.contains('\n') {
            let crlf = input.replace('\n', "\r\n");
            let candidate = convert_stream(from, to, &crlf, 3, &options()).unwrap();
            if candidate.0 != baseline.0 {
                failures.push(format!("{from:?}->{to:?}: CRLF input changed output"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "stream chunking invariance failures:\n{}",
        failures.join("\n\n")
    );
}

#[test]
fn stream_finish_flushes_and_is_idempotent() {
    // The final event has no terminating blank line; finish() must flush it.
    let input = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}";
    let mut converter = StreamConverter::new(OUT, A, O, options()).unwrap();
    let mut output = converter.push(input.as_bytes()).unwrap();
    output.push_str(&converter.finish().unwrap());
    assert!(
        output.contains("[DONE]"),
        "finish must terminate the OpenAI stream: {output}"
    );
    assert!(
        output.contains("\"finish_reason\":\"stop\""),
        "missing finish chunk: {output}"
    );
    assert_eq!(converter.finish().unwrap(), "");
    assert!(matches!(
        converter.push(b"data: {}\n\n"),
        Err(Error::InvalidSse(_))
    ));
}

#[test]
fn stream_matches_nonstream_semantics() {
    // Anthropic -> OpenAI.
    let nonstream_body = json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
        "content": [
            {"type": "thinking", "thinking": "t", "signature": "sig"},
            {"type": "text", "text": "hello"},
            {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {"x": 1}}
        ],
        "stop_reason": "tool_use", "stop_sequence": null,
        "usage": {"input_tokens": 3, "output_tokens": 4}
    });
    let nonstream = parse_out(&conv_json(OUT, A, O, &nonstream_body));
    let nonstream_message = &nonstream["choices"][0]["message"];

    let stream_input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"t\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\": 1}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (stream_output, _) = convert_stream(A, O, stream_input, 5, &options()).unwrap();
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls: Vec<(String, String, String)> = Vec::new();
    let mut finish = None;
    for (_, data) in parse_sse(&stream_output) {
        if data.trim() == "[DONE]" {
            continue;
        }
        let chunk: Value = serde_json::from_str(&data).unwrap();
        for choice in chunk["choices"].as_array().cloned().unwrap_or_default() {
            let delta = &choice["delta"];
            if let Some(content) = delta["content"].as_str() {
                text.push_str(content);
            }
            if let Some(value) = delta["reasoning_content"].as_str() {
                reasoning.push_str(value);
            }
            for call in delta["tool_calls"].as_array().cloned().unwrap_or_default() {
                let index = call["index"].as_u64().unwrap() as usize;
                while calls.len() <= index {
                    calls.push((String::new(), String::new(), String::new()));
                }
                if let Some(id) = call["id"].as_str() {
                    calls[index].0 = id.to_string();
                }
                if let Some(name) = call["function"]["name"].as_str() {
                    calls[index].1 = name.to_string();
                }
                if let Some(args) = call["function"]["arguments"].as_str() {
                    calls[index].2.push_str(args);
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                finish = Some(reason.to_string());
            }
        }
    }
    assert_eq!(text, nonstream_message["content"].as_str().unwrap());
    assert_eq!(
        reasoning,
        nonstream_message["reasoning_content"].as_str().unwrap()
    );
    assert_eq!(
        finish.as_deref(),
        nonstream["choices"][0]["finish_reason"].as_str()
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        nonstream_message["tool_calls"][0]["id"].as_str().unwrap()
    );
    assert_eq!(
        calls[0].1,
        nonstream_message["tool_calls"][0]["function"]["name"]
            .as_str()
            .unwrap()
    );
    assert_eq!(
        serde_json::from_str::<Value>(&calls[0].2).unwrap(),
        serde_json::from_str::<Value>(
            nonstream_message["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap()
        )
        .unwrap()
    );

    // OpenAI -> Anthropic.
    let nonstream_body = json!({
        "id": "c1", "object": "chat.completion", "created": 5, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "hello",
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{\"x\": 1}"}}]},
            "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7}
    });
    let nonstream = parse_out(&conv_json(OUT, O, A, &nonstream_body));
    let stream_input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"x\\\": 1}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":5,\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4,\"total_tokens\":7}}\n\n",
        "data: [DONE]\n\n"
    );
    let (stream_output, _) = convert_stream(O, A, stream_input, 4, &options()).unwrap();
    let mut text = String::new();
    let mut calls: Vec<(u64, String, String, String)> = Vec::new();
    let mut stop_reason = None;
    for (_, data) in parse_sse(&stream_output) {
        let event: Value = serde_json::from_str(&data).unwrap();
        match event["type"].as_str().unwrap() {
            "content_block_start" => {
                let index = event["index"].as_u64().unwrap();
                if event["content_block"]["type"] == "tool_use" {
                    calls.push((
                        index,
                        event["content_block"]["id"].as_str().unwrap().to_string(),
                        event["content_block"]["name"].as_str().unwrap().to_string(),
                        String::new(),
                    ));
                }
            }
            "content_block_delta" => {
                if event["delta"]["type"] == "text_delta" {
                    text.push_str(event["delta"]["text"].as_str().unwrap());
                }
                if event["delta"]["type"] == "input_json_delta" {
                    let index = event["index"].as_u64().unwrap();
                    if let Some((_, _, _, args)) = calls.iter_mut().find(|(i, _, _, _)| *i == index)
                    {
                        args.push_str(event["delta"]["partial_json"].as_str().unwrap());
                    }
                }
            }
            "message_delta" => {
                stop_reason = event["delta"]["stop_reason"].as_str().map(str::to_string)
            }
            _ => {}
        }
    }
    assert_eq!(text, text_blocks(&nonstream["content"])[0]);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, nonstream["content"][1]["id"].as_str().unwrap());
    assert_eq!(
        calls[0].2,
        nonstream["content"][1]["name"].as_str().unwrap()
    );
    assert_eq!(
        serde_json::from_str::<Value>(&calls[0].3).unwrap(),
        nonstream["content"][1]["input"]
    );
    assert_eq!(stop_reason.as_deref(), nonstream["stop_reason"].as_str());
}

#[test]
fn stream_shapes_and_usage_option() {
    // Omit is the default: no usage anywhere.
    let (output, losses) = convert_stream(A, O, ANTHROPIC_RICH_STREAM, 9, &options()).unwrap();
    check_stream_shape(O, &output).unwrap();
    assert!(
        !output.contains("\"usage\""),
        "default StreamUsage::Omit must not emit usage"
    );
    assert!(
        !losses.iter().any(|loss| loss.path == "/usage"),
        "omitting usage is documented as not lossy: {losses:#?}"
    );

    // Include: regular chunks carry usage:null and a final usage-only chunk appears.
    let include_options = ConversionOptions {
        stream_usage: StreamUsage::Include,
        ..ConversionOptions::default()
    };
    let (output, _) = convert_stream(A, O, ANTHROPIC_RICH_STREAM, 9, &include_options).unwrap();
    check_stream_shape(O, &output).unwrap();
    let chunks: Vec<Value> = parse_sse(&output)
        .into_iter()
        .filter(|(_, data)| data.trim() != "[DONE]")
        .map(|(_, data)| serde_json::from_str(&data).unwrap())
        .collect();
    assert!(chunks.len() >= 3);
    let usage_chunk = chunks
        .iter()
        .find(|chunk| {
            chunk["choices"]
                .as_array()
                .is_some_and(|choices| choices.is_empty())
        })
        .expect("include_usage requires a final usage-only chunk");
    assert_eq!(usage_chunk["usage"]["prompt_tokens"], 13);
    assert_eq!(usage_chunk["usage"]["completion_tokens"], 9);
    assert_eq!(usage_chunk["usage"]["total_tokens"], 22);
    assert_eq!(
        usage_chunk["usage"]["prompt_tokens_details"]["cached_tokens"],
        2
    );
    for chunk in &chunks[..chunks.len() - 1] {
        assert_eq!(
            chunk["usage"],
            Value::Null,
            "regular chunks must carry usage:null"
        );
    }

    // Include with a source stream that has no usage: report the synthesis.
    let no_usage = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"x\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(A, O, no_usage, 11, &include_options).unwrap();
    check_stream_shape(O, &output).unwrap();
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized && loss.path == "/usage"),
        "include_usage with an empty source usage must report the omission: {losses:#?}"
    );

    // O -> A stream shape and event-name/type agreement.
    let (output, _) = convert_stream(O, A, OPENAI_RICH_STREAM, 6, &options()).unwrap();
    check_stream_shape(A, &output).unwrap();
}

#[test]
fn tool_id_and_name_sanitization_is_consistent() {
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call.1", "type": "function", "function": {"name": "f", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "call.1", "content": "r"}
        ],
        "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}]
    });
    let output = conv_json(IN, O, A, &source);
    let target = parse_out(&output);
    let tool_use_id = target["messages"][1]["content"][0]["id"].as_str().unwrap();
    let tool_result_id = target["messages"][2]["content"][0]["tool_use_id"]
        .as_str()
        .unwrap();
    assert_eq!(
        tool_use_id, tool_result_id,
        "sanitized ids must keep tool pairs matched"
    );
    assert!(
        tool_use_id.starts_with("toolu_sanitized_"),
        "unexpected sanitized id {tool_use_id}"
    );
    assert_has_loss(
        &output.losses,
        "/messages/1/tool_calls/0/id",
        LossKind::Invalid,
        "tool call id",
    );
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid
                && loss.value.as_ref().and_then(Value::as_str) == Some("call.1")),
        "the original id must be preserved in the loss value"
    );

    // A valid id must not be rewritten.
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [{"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "r"}]
    });
    let target = parse_out(&conv_json(IN, O, A, &source));
    assert_eq!(target["messages"][1]["content"][0]["id"], "call_1");
    assert_eq!(target["messages"][2]["content"][0]["tool_use_id"], "call_1");

    // Anthropic tool names longer than OpenAI's 64-byte limit are shortened
    // deterministically and stay consistent between definition and call.
    let long_name = format!("tool_{}", "y".repeat(90));
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": long_name, "input": {}}]}
        ],
        "tools": [{"name": long_name, "input_schema": {"type": "object"}}]
    });
    let output = conv_json(IN, A, O, &source);
    let target = parse_out(&output);
    let definition = target["tools"][0]["function"]["name"].as_str().unwrap();
    let call = target["messages"][1]["tool_calls"][0]["function"]["name"]
        .as_str()
        .unwrap();
    assert_eq!(definition, call);
    assert!(
        definition.len() <= 64,
        "OpenAI function names are limited to 64 bytes: {definition}"
    );
    assert_has_loss(
        &output.losses,
        "/tools/0/name",
        LossKind::Approximated,
        "long tool definition name",
    );
    assert_has_loss(
        &output.losses,
        "/messages/1/content/0/name",
        LossKind::Approximated,
        "long tool call name",
    );

    // The named tool_choice follows the same shortening.
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [{"role": "user", "content": "q"}],
        "tools": [{"name": long_name, "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "tool", "name": long_name}
    });
    let output = conv_json(IN, A, O, &source);
    let target = parse_out(&output);
    assert_eq!(
        target["tool_choice"]["function"]["name"].as_str().unwrap(),
        definition
    );
    assert_has_loss(
        &output.losses,
        "/tool_choice/name",
        LossKind::Approximated,
        "long tool choice name",
    );
}

#[test]
fn thinking_field_options_are_honored() {
    let source = json!({
        "id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "thinking", "thinking": "t", "signature": "sig"}, {"type": "text", "text": "a"}],
        "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let response_body = json(&source);
    let body = response_body.clone();
    for (field, expected_key) in [
        (ThinkingField::ReasoningContent, "reasoning_content"),
        (ThinkingField::Reasoning, "reasoning"),
        (ThinkingField::Custom("thoughts".into()), "thoughts"),
    ] {
        let options = ConversionOptions {
            thinking: field,
            ..ConversionOptions::default()
        };
        let output = conv_opts(OUT, A, O, &body, &options).unwrap();
        let target = parse_out(&output);
        let message = &target["choices"][0]["message"];
        assert_eq!(
            message[expected_key], "t",
            "thinking text must use the configured field"
        );
        assert_has_loss(
            &output.losses,
            "/content/0/signature",
            LossKind::Dropped,
            "signature",
        );
    }

    let options = ConversionOptions {
        thinking: ThinkingField::Drop,
        ..ConversionOptions::default()
    };
    let output = conv_opts(OUT, A, O, &body, &options).unwrap();
    let target = parse_out(&output);
    let message = &target["choices"][0]["message"];
    assert!(message.get("reasoning_content").is_none());
    assert!(message.get("reasoning").is_none());
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.path == "/content/0"),
        "dropping thinking must be reported: {:#?}",
        output.losses
    );

    // OpenAI reasoning input replayed into an Anthropic request.
    let source = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "q"},
            {"role": "assistant", "content": "a", "reasoning_content": "r"}],
        "max_tokens": 1
    });
    let body = json(&source);
    let options = ConversionOptions {
        thinking: ThinkingField::Drop,
        ..ConversionOptions::default()
    };
    let output = conv_opts(IN, O, A, &body, &options).unwrap();
    let target = parse_out(&output);
    assert!(
        !target["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["type"] == "thinking"),
        "ThinkingField::Drop must not produce a thinking block"
    );
    assert_has_loss(
        &output.losses,
        "/messages/1/reasoning_content",
        LossKind::Dropped,
        "dropped reasoning",
    );

    // A custom name colliding with a standard message field is treated as Drop.
    let options = ConversionOptions {
        thinking: ThinkingField::Custom("content".into()),
        ..ConversionOptions::default()
    };
    let output = conv_opts(OUT, A, O, &response_body, &options).unwrap();
    let target = parse_out(&output);
    assert_eq!(target["choices"][0]["message"]["content"], "a");
    assert_eq!(target["choices"][0]["message"]["role"], "assistant");
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped)
    );
}

#[test]
fn max_tokens_field_options_are_honored() {
    let source =
        json!({"model": "m", "max_tokens": 100, "messages": [{"role": "user", "content": "q"}]});
    let body = json(&source);
    let default = parse_out(&conv_opts(IN, A, O, &body, &options()).unwrap());
    assert_eq!(default["max_completion_tokens"], 100);
    assert!(default.get("max_tokens").is_none());
    let legacy = parse_out(
        &conv_opts(
            IN,
            A,
            O,
            &body,
            &ConversionOptions {
                max_tokens_field: MaxTokensField::MaxTokens,
                ..ConversionOptions::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(legacy["max_tokens"], 100);
    assert!(legacy.get("max_completion_tokens").is_none());

    // OpenAI request without either limit: synthesize the configured default.
    let source = json!({"model": "m", "messages": [{"role": "user", "content": "q"}]});
    let body = json(&source);
    let options = ConversionOptions {
        default_max_tokens: 777,
        ..ConversionOptions::default()
    };
    let output = conv_opts(IN, O, A, &body, &options).unwrap();
    let target = parse_out(&output);
    assert_eq!(target["max_tokens"], 777);
    assert_has_loss(
        &output.losses,
        "/max_tokens",
        LossKind::Synthesized,
        "default max tokens",
    );
    let strict = ConversionOptions {
        strict: true,
        ..options
    };
    assert!(matches!(
        conv_opts(IN, O, A, &body, &strict),
        Err(Error::Lossy { .. })
    ));

    // Both OpenAI fields: max_completion_tokens wins and max_tokens is reported.
    let source = json!({"model": "m", "max_completion_tokens": 512, "max_tokens": 256, "messages": [{"role": "user", "content": "q"}]});
    let output = conv_json(IN, O, A, &source);
    assert_eq!(parse_out(&output)["max_tokens"], 512);
    assert_has_loss(
        &output.losses,
        "/max_tokens",
        LossKind::Dropped,
        "shadowed max_tokens",
    );

    let source =
        json!({"model": "m", "max_tokens": 256, "messages": [{"role": "user", "content": "q"}]});
    assert_eq!(parse_out(&conv_json(IN, O, A, &source))["max_tokens"], 256);
}

#[test]
fn reasoning_replay_option_is_honored() {
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [{"role": "user", "content": "q"},
            {"role": "assistant", "content": "a", "reasoning_content": "r"}]
    });
    let body = json(&source);
    let dropped = parse_out(&conv_opts(IN, O, A, &body, &options()).unwrap());
    assert!(
        !dropped["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["type"] == "thinking"),
        "default ReasoningReplay::Drop must not replay unsigned thinking"
    );

    let options = ConversionOptions {
        reasoning_replay: ReasoningReplay::UnsignedThinking,
        ..ConversionOptions::default()
    };
    let output = conv_opts(IN, O, A, &body, &options).unwrap();
    let target = parse_out(&output);
    let blocks = target["messages"][1]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "thinking");
    assert_eq!(blocks[0]["thinking"], "r");
    assert_eq!(blocks[0]["signature"], "");
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized
                && loss.description.contains("empty signature")),
        "replaying unsigned thinking must be reported: {:#?}",
        output.losses
    );

    // Anthropic responses always synthesize an empty signature.
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "a", "reasoning_content": "r"}, "finish_reason": "stop"}]
    });
    let output = conv_json(OUT, O, A, &source);
    let target = parse_out(&output);
    assert_eq!(target["content"][0]["type"], "thinking");
    assert_eq!(target["content"][0]["signature"], "");
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized
                && loss.path == "/choices/0/message/reasoning_content"),
        "response thinking signature synthesis must be reported: {:#?}",
        output.losses
    );
}

#[test]
fn deepseek_extensions_are_mapped() {
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "a", "reasoning_content": "thought"},
            "finish_reason": "insufficient_system_resource"}],
        "usage": {"prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120,
            "prompt_cache_hit_tokens": 40, "prompt_cache_miss_tokens": 60},
        "service_tier": "priority"
    });
    let output = conv_json(OUT, O, A, &source);
    let target = parse_out(&output);
    let blocks = target["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "thinking");
    assert_eq!(blocks[0]["thinking"], "thought");
    assert_eq!(blocks[0]["signature"], "");
    assert_eq!(target["stop_reason"], "pause_turn");
    assert_eq!(target["usage"]["input_tokens"], 60);
    assert_eq!(target["usage"]["cache_read_input_tokens"], 40);
    assert_eq!(target["usage"]["output_tokens"], 20);
    assert_eq!(target["usage"]["service_tier"], "priority");
    assert_has_loss(
        &output.losses,
        "/choices/0/finish_reason",
        LossKind::Approximated,
        "insufficient_system_resource",
    );

    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "a"}, "finish_reason": "aborted"}]
    });
    let target = parse_out(&conv_json(OUT, O, A, &source));
    assert_eq!(target["stop_reason"], "pause_turn");

    // A disagreement between DeepSeek hit tokens and cached_tokens is reported.
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "a"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 100, "completion_tokens": 1, "total_tokens": 101,
            "prompt_cache_hit_tokens": 40,
            "prompt_tokens_details": {"cached_tokens": 20}}
    });
    let output = conv_json(OUT, O, A, &source);
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.path == "/usage" && loss.kind == LossKind::Dropped),
        "disagreeing cache counters must be reported: {:#?}",
        output.losses
    );

    // Streamed reasoning_content becomes an Anthropic thinking block.
    let stream = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"r\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(O, A, stream, 7, &options()).unwrap();
    let events = parse_sse(&output);
    assert!(
        events
            .iter()
            .any(|(_, data)| data.contains("\"thinking_delta\"") && data.contains("\"r\""))
    );
}

#[test]
fn timestamp_policy_is_honored() {
    let source = json!({
        "id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let body = json(&source);
    let fixed = conv_opts(
        OUT,
        A,
        O,
        &body,
        &ConversionOptions {
            timestamp: TimestampPolicy::Fixed(1_234_567),
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    assert_eq!(parse_out(&fixed)["created"], 1_234_567);
    assert_has_loss(
        &fixed.losses,
        "/created",
        LossKind::Synthesized,
        "fixed timestamp",
    );

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let now = conv_opts(
        OUT,
        A,
        O,
        &body,
        &ConversionOptions {
            timestamp: TimestampPolicy::Now,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    let created = parse_out(&now)["created"].as_i64().unwrap();
    assert!(
        created >= before,
        "TimestampPolicy::Now must use the current time"
    );
}

// ------------------------------------------------- semantics and mappings

#[test]
fn service_tier_mappings() {
    // OpenAI request -> Anthropic request.
    for (tier, expected, lossy) in [
        ("auto", "auto", false),
        ("default", "standard_only", false),
        ("flex", "standard_only", true),
        ("scale", "standard_only", true),
        ("priority", "auto", false),
        ("fast", "auto", false),
    ] {
        let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": "q"}], "service_tier": tier});
        let output = conv_json(IN, O, A, &source);
        let target = parse_out(&output);
        assert_eq!(target["service_tier"], expected, "request tier {tier}");
        assert_eq!(
            has_loss(&output.losses, "/service_tier", LossKind::Approximated),
            lossy,
            "request tier {tier} loss: {:#?}",
            output.losses
        );
    }

    // Anthropic request -> OpenAI request.
    for (tier, expected, lossy) in [("auto", "auto", false), ("standard_only", "default", false)] {
        let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": "q"}], "service_tier": tier});
        let output = conv_json(IN, A, O, &source);
        assert_eq!(
            parse_out(&output)["service_tier"],
            expected,
            "request tier {tier}"
        );
        assert_eq!(
            has_loss(&output.losses, "/service_tier", LossKind::Approximated),
            lossy
        );
    }

    // Anthropic speed maps to OpenAI's fast service tier unless a tier wins.
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": "q"}], "speed": "fast"});
    let output = conv_json(IN, A, O, &source);
    assert_eq!(parse_out(&output)["service_tier"], "fast");
    assert!(output.losses.is_empty());
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": "q"}], "speed": "fast", "service_tier": "auto"});
    let output = conv_json(IN, A, O, &source);
    assert_eq!(parse_out(&output)["service_tier"], "auto");
    assert_has_loss(
        &output.losses,
        "/speed",
        LossKind::Dropped,
        "shadowed speed",
    );

    // OpenAI response tier -> Anthropic usage tier.
    for (tier, expected, lossy) in [
        ("auto", "standard", true),
        ("default", "standard", false),
        ("priority", "priority", false),
        ("fast", "priority", true),
        ("flex", "standard", true),
        ("scale", "standard", true),
    ] {
        let source = json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
            "service_tier": tier
        });
        let output = conv_json(OUT, O, A, &source);
        assert_eq!(
            parse_out(&output)["usage"]["service_tier"],
            expected,
            "response tier {tier}"
        );
        assert_eq!(
            has_loss(&output.losses, "/service_tier", LossKind::Approximated),
            lossy,
            "response tier {tier}: {:#?}",
            output.losses
        );
    }

    // Anthropic response tier -> OpenAI response tier.
    for (tier, expected, lossy) in [
        ("standard", "default", false),
        ("priority", "priority", false),
        ("batch", "flex", true),
    ] {
        let source = json!({
            "id": "m", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1, "service_tier": tier}
        });
        let output = conv_json(OUT, A, O, &source);
        assert_eq!(
            parse_out(&output)["service_tier"],
            expected,
            "response tier {tier}"
        );
        assert_eq!(
            has_loss(
                &output.losses,
                "/usage/service_tier",
                LossKind::Approximated
            ),
            lossy,
            "response tier {tier}: {:#?}",
            output.losses
        );
    }
}

#[test]
fn stop_reason_mappings() {
    for (finish, expected, lossy) in [
        ("stop", "end_turn", false),
        ("length", "max_tokens", false),
        ("tool_calls", "tool_use", false),
        ("content_filter", "refusal", true),
        ("function_call", "tool_use", true),
    ] {
        let source = json!({
            "id": "c", "object": "chat.completion", "created": 1, "model": "m",
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": finish}]
        });
        let output = conv_json(OUT, O, A, &source);
        assert_eq!(
            parse_out(&output)["stop_reason"],
            expected,
            "finish {finish}"
        );
        assert_eq!(
            has_loss(
                &output.losses,
                "/choices/0/finish_reason",
                LossKind::Approximated
            ),
            lossy,
            "finish {finish}: {:#?}",
            output.losses
        );
    }

    for (reason, expected, lossy) in [
        ("end_turn", "stop", false),
        ("max_tokens", "length", false),
        ("tool_use", "tool_calls", false),
        ("stop_sequence", "stop", true),
        ("pause_turn", "stop", true),
        ("refusal", "content_filter", true),
        ("model_context_window_exceeded", "length", true),
    ] {
        let source = json!({
            "id": "m", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "text", "text": "x"}], "stop_reason": reason, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        });
        let output = conv_json(OUT, A, O, &source);
        assert_eq!(
            parse_out(&output)["choices"][0]["finish_reason"],
            expected,
            "stop {reason}"
        );
        assert_eq!(
            has_loss(&output.losses, "/stop_reason", LossKind::Approximated),
            lossy,
            "stop {reason}: {:#?}",
            output.losses
        );
    }

    // Missing reasons are synthesized.
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": null}]
    });
    let output = conv_json(OUT, O, A, &source);
    assert_eq!(parse_out(&output)["stop_reason"], "end_turn");
    assert_has_loss(
        &output.losses,
        "/choices/0/finish_reason",
        LossKind::Synthesized,
        "missing finish reason",
    );

    let source = json!({
        "id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "text", "text": "x"}], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let output = conv_json(OUT, A, O, &source);
    assert_eq!(parse_out(&output)["choices"][0]["finish_reason"], "stop");
    assert_has_loss(
        &output.losses,
        "/stop_reason",
        LossKind::Synthesized,
        "missing stop reason",
    );
}

#[test]
fn usage_mappings_are_consistent() {
    // OpenAI -> Anthropic: prompt_tokens excludes cached/cache-write tokens.
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 4},
            "completion_tokens_details": {"reasoning_tokens": 3}}
    });
    let forward = conv_json(OUT, O, A, &source);
    let anthropic = parse_out(&forward);
    assert_eq!(
        anthropic["usage"],
        json!({
            "input_tokens": 4, "output_tokens": 5,
            "cache_read_input_tokens": 2, "cache_creation_input_tokens": 4,
            "output_tokens_details": {"thinking_tokens": 3}
        })
    );
    let reverse = conv_json(OUT, A, O, &anthropic);
    let openai = parse_out(&reverse);
    assert_eq!(
        openai["usage"],
        json!({
            "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 4},
            "completion_tokens_details": {"reasoning_tokens": 3}
        })
    );

    // Anthropic -> OpenAI: prompt_tokens includes cached tokens; cache-write TTL
    // breakdown and server tool counters are reported as dropped.
    let source = json!({
        "id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 12, "output_tokens": 7,
            "cache_read_input_tokens": 3,
            "cache_creation": {"ephemeral_5m_input_tokens": 2, "ephemeral_1h_input_tokens": 4},
            "server_tool_use": {"web_search_requests": 1, "web_fetch_requests": 2},
            "output_tokens_details": {"thinking_tokens": 5}}
    });
    let output = conv_json(OUT, A, O, &source);
    let openai = parse_out(&output);
    assert_eq!(
        openai["usage"],
        json!({
            "prompt_tokens": 21, "completion_tokens": 7, "total_tokens": 28,
            "prompt_tokens_details": {"cached_tokens": 3, "cache_write_tokens": 6},
            "completion_tokens_details": {"reasoning_tokens": 5}
        })
    );
    assert_has_loss(
        &output.losses,
        "/usage/cache_creation",
        LossKind::Dropped,
        "cache TTL breakdown",
    );
    assert_has_loss(
        &output.losses,
        "/usage/server_tool_use",
        LossKind::Dropped,
        "server tool usage",
    );

    // Round trip loses the cache-write TTL split (reported), keeping the total.
    let back = conv_json(OUT, O, A, &openai);
    let anthropic = parse_out(&back);
    assert_eq!(anthropic["usage"]["input_tokens"], 12);
    assert_eq!(anthropic["usage"]["cache_read_input_tokens"], 3);
    assert_eq!(anthropic["usage"]["cache_creation_input_tokens"], 6);
    assert_eq!(anthropic["usage"]["output_tokens"], 7);
}

#[test]
fn error_body_conversions_are_typed() {
    let source = json!({"error": {"type": "invalid_request_error", "message": "bad", "code": "c", "param": "p"}});
    let output = conv_json(OUT, O, A, &source);
    let target = parse_out(&output);
    check_error_shape(A, &target).unwrap();
    assert_eq!(
        target,
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "bad"}})
    );
    assert_has_loss(
        &output.losses,
        "/error/code",
        LossKind::Dropped,
        "error code",
    );
    assert_has_loss(
        &output.losses,
        "/error/param",
        LossKind::Dropped,
        "error param",
    );

    for (input, expected) in [
        ("insufficient_quota", "billing_error"),
        ("server_error", "api_error"),
        ("weird_error", "api_error"),
    ] {
        let source = json!({"error": {"type": input, "message": "m"}});
        let output = conv_json(OUT, O, A, &source);
        let target = parse_out(&output);
        check_error_shape(A, &target).unwrap();
        assert_eq!(target["error"]["type"], expected, "error type {input}");
        assert_has_loss(
            &output.losses,
            "/error/type",
            LossKind::Approximated,
            "error type mapping",
        );
    }

    let source = json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}, "request_id": "req_1"});
    let output = conv_json(OUT, A, O, &source);
    let target = parse_out(&output);
    check_error_shape(O, &target).unwrap();
    assert_eq!(
        target,
        json!({"error": {"type": "overloaded_error", "message": "busy", "param": null, "code": null}})
    );
    assert_has_loss(
        &output.losses,
        "/request_id",
        LossKind::Dropped,
        "request id",
    );

    for (input, expected) in [
        ("billing_error", "insufficient_quota"),
        ("timeout_error", "api_error"),
        ("conflict_error", "invalid_request_error"),
        ("request_too_large", "invalid_request_error"),
        ("memory_precondition_failed_error", "api_error"),
    ] {
        let source = json!({"type": "error", "error": {"type": input, "message": "m"}});
        let output = conv_json(OUT, A, O, &source);
        let target = parse_out(&output);
        check_error_shape(O, &target).unwrap();
        assert_eq!(target["error"]["type"], expected, "error type {input}");
    }
}

#[test]
fn empty_content_is_normalized() {
    // Empty OpenAI user string: Anthropic requires non-empty request text blocks.
    let source =
        json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": ""}]});
    let output = conv_json(IN, O, A, &source);
    let target = parse_out(&output);
    assert_eq!(
        target["messages"][0]["content"],
        json!([{"type": "text", "text": " "}])
    );
    assert_has_loss(
        &output.losses,
        "/messages/0/content",
        LossKind::Invalid,
        "empty text block",
    );

    // Empty Anthropic user string is representable in OpenAI as "".
    let source =
        json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": ""}]});
    let output = conv_json(IN, A, O, &source);
    assert_eq!(parse_out(&output)["messages"][0]["content"], "");

    // Assistant message with no content or calls: keep the Anthropic request valid.
    let source = json!({"model": "m", "max_tokens": 1, "messages": [
        {"role": "user", "content": "q"}, {"role": "assistant", "content": null}
    ]});
    let output = conv_json(IN, O, A, &source);
    assert_eq!(
        parse_out(&output)["messages"][1]["content"],
        json!([{"type": "text", "text": " "}])
    );
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Synthesized && loss.path == "/messages/1"),
        "empty assistant message must be reported: {:#?}",
        output.losses
    );

    // Empty OpenAI response content becomes an empty Anthropic text block.
    let source = json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": ""}, "finish_reason": "stop"}]});
    let output = conv_json(OUT, O, A, &source);
    assert_eq!(
        parse_out(&output)["content"],
        json!([{"type": "text", "text": ""}])
    );
    assert_has_loss(
        &output.losses,
        "/choices/0/message/content",
        LossKind::Synthesized,
        "empty response content",
    );

    // Empty Anthropic response content becomes a null OpenAI content.
    let source = json!({"id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [], "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}});
    let output = conv_json(OUT, A, O, &source);
    assert_eq!(
        parse_out(&output)["choices"][0]["message"]["content"],
        Value::Null
    );
    assert_eq!(
        output.losses.len(),
        1,
        "only `created` is synthesized: {:#?}",
        output.losses
    );
}

#[test]
fn image_and_document_mappings() {
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
        {"type": "text", "text": "look"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo=", "detail": "high"}}
    ]}]});
    let output = conv_json(IN, O, A, &source);
    let target = parse_out(&output);
    assert_eq!(
        target["messages"][0]["content"][1],
        json!({
            "type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}
        })
    );
    assert_has_loss(
        &output.losses,
        "/messages/0/content/1/image_url/detail",
        LossKind::Dropped,
        "image detail",
    );
    let back = conv_json(IN, A, O, &target);
    assert_eq!(
        parse_out(&back)["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,iVBORw0KGgo="
    );

    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
        {"type": "file", "file": {"filename": "notes.txt", "file_data": "data:text/plain;base64,aGVsbG8="}}
    ]}]});
    let target = parse_out(&conv_json(IN, O, A, &source));
    assert_eq!(
        target["messages"][0]["content"][0],
        json!({
            "type": "document",
            "source": {"type": "text", "media_type": "text/plain", "data": "hello"},
            "title": "notes.txt"
        })
    );
    let back = parse_out(&conv_json(IN, A, O, &target));
    assert_eq!(
        back["messages"][0]["content"][0]["file"],
        json!({"filename": "notes.txt", "file_data": "data:text/plain;base64,aGVsbG8="})
    );

    // Anthropic image file reference maps to an OpenAI file part (approximated).
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
        {"type": "image", "source": {"type": "file", "file_id": "file-img"}}
    ]}]});
    let output = conv_json(IN, A, O, &source);
    let target = parse_out(&output);
    assert_eq!(target["messages"][0]["content"][0]["type"], "file");
    assert_has_loss(
        &output.losses,
        "/messages/0/content/0",
        LossKind::Approximated,
        "image file reference",
    );

    // Document content sources are flattened into OpenAI parts with a reorder loss.
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
        {"type": "document", "source": {"type": "content", "content": [
            {"type": "text", "text": "part one"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}
        ]}}
    ]}]});
    let output = conv_json(IN, A, O, &source);
    let target = parse_out(&output);
    let parts = target["messages"][0]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["text"], "part one");
    assert_eq!(parts[1]["type"], "image_url");
    assert_has_loss(
        &output.losses,
        "/messages/0/content/0/source/content",
        LossKind::Reordered,
        "document flattening",
    );

    // URL documents have no OpenAI representation.
    let source = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "user", "content": [
        {"type": "document", "source": {"type": "url", "url": "https://e.com/d.pdf"}}
    ]}]});
    let output = conv_json(IN, A, O, &source);
    assert_has_loss(
        &output.losses,
        "/messages/0/content/0/source/url",
        LossKind::Dropped,
        "document url",
    );
    let target = parse_out(&output);
    assert_eq!(target["messages"][0]["content"], "");
}

#[test]
fn consecutive_user_messages_are_merged() {
    // Anthropic combines consecutive user turns server-side; the converter
    // performs the same normalization up front. Document that no loss is
    // reported and that the reverse conversion keeps the merged shape.
    let source = json!({"model": "m", "max_tokens": 1, "messages": [
        {"role": "user", "content": "one"},
        {"role": "user", "content": "two"}
    ]});
    let output = conv_json(IN, O, A, &source);
    assert!(
        output.losses.is_empty(),
        "merging consecutive user turns currently reports no loss: {:#?}",
        output.losses
    );
    let target = parse_out(&output);
    assert_eq!(target["messages"].as_array().unwrap().len(), 1);
    assert_eq!(
        target["messages"][0]["content"],
        json!([
            {"type": "text", "text": "one"}, {"type": "text", "text": "two"}
        ])
    );
    let back = parse_out(&conv_json(IN, A, O, &target));
    assert_eq!(back["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn stream_strict_mode_contract() {
    let strict = ConversionOptions {
        strict: true,
        ..ConversionOptions::default()
    };

    // Error-only frames are lossless: strict mode must succeed.
    let anthropic_error = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";
    let (plain_output, losses) = convert_stream(A, O, anthropic_error, 7, &options()).unwrap();
    assert!(!plain_output.is_empty());
    assert!(
        losses.is_empty(),
        "error-only conversion should be lossless: {losses:#?}"
    );
    assert!(convert_stream(A, O, anthropic_error, 7, &strict).is_ok());

    let openai_error = "data: {\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";
    let (_, losses) = convert_stream(O, A, openai_error, 7, &options()).unwrap();
    assert!(
        losses.is_empty(),
        "error-only conversion should be lossless: {losses:#?}"
    );
    assert!(convert_stream(O, A, openai_error, 7, &strict).is_ok());

    // Regular message streams always synthesize/drop `created`, so strict fails.
    let (_, losses) = convert_stream(A, O, ANTHROPIC_RICH_STREAM, 7, &options()).unwrap();
    assert!(!losses.is_empty());
    match convert_stream(A, O, ANTHROPIC_RICH_STREAM, 7, &strict) {
        Err(Error::Lossy { losses }) => assert!(!losses.is_empty()),
        other => panic!("expected Error::Lossy, got {other:?}"),
    }
    let (_, losses) = convert_stream(O, A, OPENAI_RICH_STREAM, 7, &options()).unwrap();
    assert!(!losses.is_empty());
    match convert_stream(O, A, OPENAI_RICH_STREAM, 7, &strict) {
        Err(Error::Lossy { losses }) => assert!(!losses.is_empty()),
        other => panic!("expected Error::Lossy, got {other:?}"),
    }
}

// ------------------------------------------------------------ fuzz tests

fn random_string(rng: &mut Rng) -> String {
    const PIECES: &[&str] = &[
        "",
        "a",
        "hello world",
        "é",
        "👋🏽",
        "世界",
        "line\nbreak",
        "tab\there",
        "\u{0}",
        "quote\"backslash\\",
        "{\"looks\":\"json\"}",
        "[1,2,3]",
        "null",
        "-0.5",
        "data:image/png;base64,AA==",
    ];
    if rng.chance(20) {
        return "x".repeat(rng.below(300));
    }
    let mut out = String::new();
    for _ in 0..rng.below(4) {
        out.push_str(PIECES[rng.below(PIECES.len())]);
    }
    out
}

fn random_number(rng: &mut Rng) -> Value {
    match rng.below(8) {
        0 => json!(0),
        1 => json!(1),
        2 => json!(-1),
        3 => json!(u64::MAX),
        4 => json!(i64::MIN),
        5 => json!(rng.next()),
        6 => json!((rng.next() % 1000) as f64 / 10.0),
        _ => json!(rng.below(100)),
    }
}

fn random_value(rng: &mut Rng, depth: usize) -> Value {
    let max = if depth >= 4 { 5 } else { 9 };
    match rng.below(max) {
        0 => Value::Null,
        1 => Value::Bool(rng.chance(2)),
        2 | 3 => random_number(rng),
        4 => Value::String(random_string(rng)),
        5 | 6 => Value::Array(
            (0..rng.below(4))
                .map(|_| random_value(rng, depth + 1))
                .collect(),
        ),
        _ => {
            let mut map = serde_json::Map::new();
            for _ in 0..rng.below(4) {
                map.insert(random_string(rng), random_value(rng, depth + 1));
            }
            Value::Object(map)
        }
    }
}

fn mutate_value(rng: &mut Rng, value: &Value, depth: usize) -> Value {
    if depth > 5 {
        return value.clone();
    }
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                if rng.chance(9) {
                    continue;
                }
                out.insert(
                    key.clone(),
                    if rng.chance(6) {
                        random_value(rng, depth + 1)
                    } else {
                        mutate_value(rng, item, depth + 1)
                    },
                );
            }
            if rng.chance(5) {
                out.insert(random_string(rng), random_value(rng, depth + 1));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            let mut out: Vec<Value> = Vec::new();
            for item in items {
                if rng.chance(9) {
                    continue;
                }
                out.push(if rng.chance(6) {
                    random_value(rng, depth + 1)
                } else {
                    mutate_value(rng, item, depth + 1)
                });
            }
            if rng.chance(6) {
                out.push(random_value(rng, depth + 1));
            }
            if rng.chance(10) {
                out.truncate(0);
            }
            Value::Array(out)
        }
        _ => {
            if rng.chance(5) {
                random_value(rng, depth + 1)
            } else {
                value.clone()
            }
        }
    }
}

fn check_bounds(losses: &[nazgul::Loss]) -> Option<String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_loss_bounds(losses, "fuzz")
    }));
    result.err().map(|payload| panic_payload(payload))
}

fn strict_invariant(
    nonstrict: &Result<nazgul::ConversionOutput, Error>,
    strict: &Result<nazgul::ConversionOutput, Error>,
) -> Option<String> {
    match (nonstrict, strict) {
        (Ok(output), Ok(_)) if !output.losses.is_empty() => {
            Some("strict mode accepted a conversion that reported losses".into())
        }
        (Ok(_), Err(Error::Lossy { losses })) if losses.is_empty() => {
            Some("strict mode returned Lossy with an empty loss list".into())
        }
        (Ok(output), Err(Error::Lossy { .. })) if output.losses.is_empty() => {
            Some("strict mode rejected a lossless conversion".into())
        }
        (Ok(_), Err(_)) => None,
        (Err(_), Ok(_)) => Some("strict mode succeeded where non-strict mode failed".into()),
        _ => None,
    }
}

#[test]
fn fuzz_arbitrary_json_never_panics_and_respects_strict_mode() {
    let mut rng = Rng::new(0x5EED_2026_1125);
    let fixtures = [
        json!({"model": "m", "messages": [{"role": "user", "content": "q"}], "max_tokens": 1}),
        json!({"model": "c", "max_tokens": 2, "messages": [{"role": "user", "content": [{"type": "text", "text": "q"}]}], "thinking": {"type": "enabled", "budget_tokens": 1024}}),
        json!({"id": "c", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}}),
        json!({"id": "m", "type": "message", "role": "assistant", "model": "m", "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 2}}),
        json!({"error": {"type": "invalid_request_error", "message": "bad", "code": "c"}}),
        json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}, "request_id": "r"}),
    ];
    let combos = [(IN, O, A), (IN, A, O), (OUT, O, A), (OUT, A, O)];
    let mut failures = Vec::new();
    let mut panics = Vec::new();
    for index in 0..600 {
        let value = if index % 2 == 0 {
            random_value(&mut rng, 0)
        } else {
            let fixture = &fixtures[rng.below(fixtures.len())];
            let mut value = fixture.clone();
            for _ in 0..rng.below(3) + 1 {
                value = mutate_value(&mut rng, &value, 0);
            }
            value
        };
        let body = json(&value);
        for (direction, from, to) in combos {
            let label = format!("#{index} {direction:?} {from:?}->{to:?}");
            let outcome = catch_convert(direction, from, to, &body);
            match outcome {
                Err(panic) => {
                    panics.push(format!("{label}: PANIC {panic}"));
                    continue;
                }
                Ok(Err(_)) => {}
                Ok(Ok(ref output)) => {
                    if let Err(error) =
                        check_output_shape(direction, to, &output.body, output.is_stream)
                    {
                        failures.push(format!("{label}: bad target shape: {error}"));
                    }
                    if let Some(bounds) = check_bounds(&output.losses) {
                        failures.push(format!("{label}: loss invariant: {bounds}"));
                    }
                }
            }
            let strict_options = ConversionOptions {
                strict: true,
                ..ConversionOptions::default()
            };
            let strict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                nazgul::convert_with_options(direction, from, to, &body, &strict_options)
            }))
            .map_err(panic_payload);
            match strict {
                Err(panic) => panics.push(format!("{label}: PANIC in strict mode {panic}")),
                Ok(strict_result) => {
                    let nonstrict = match &outcome {
                        Ok(result) => result,
                        Err(_) => unreachable!(),
                    };
                    if let Some(problem) = strict_invariant(nonstrict, &strict_result) {
                        failures.push(format!("{label}: {problem}"));
                    }
                    if let Ok(strict_output) = &strict_result
                        && let Err(error) = check_output_shape(
                            direction,
                            to,
                            &strict_output.body,
                            strict_output.is_stream,
                        )
                    {
                        failures.push(format!("{label}: bad strict target shape: {error}"));
                    }
                }
            }
        }
    }
    assert!(
        panics.is_empty() && failures.is_empty(),
        "fuzz found {} panics and {} contract violations\npanics:\n{}\nviolations:\n{}",
        panics.len(),
        failures.len(),
        panics
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn random_sse_bytes(rng: &mut Rng) -> Vec<u8> {
    let fragments: &[&str] = &[
        "event: message_start\n",
        "event: content_block_start\n",
        "event: content_block_delta\n",
        "event: content_block_stop\n",
        "event: message_delta\n",
        "event: message_stop\n",
        "event: ping\n",
        "event: error\n",
        "event: unknown\n",
        "data: {\"type\":\"ping\"}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"é👋\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"t\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"s\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
        "data: not-json\n\n",
        "data: {\"error\":{\"type\":\"api_error\",\"message\":\"x\"}}\n\n",
        "data: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"x\"}}\n\n",
        ": comment\n\n",
        "\n",
        "id: 7\n",
        "retry: 100\n",
        "event:message_start\n",
        "data:{\"type\":\"message_start\"}\n\n",
    ];
    let mut out = Vec::new();
    for _ in 0..rng.below(12) + 1 {
        if rng.chance(12) {
            for _ in 0..rng.below(8) + 1 {
                out.push(rng.next() as u8);
            }
        } else {
            out.extend_from_slice(fragments[rng.below(fragments.len())].as_bytes());
        }
    }
    if rng.chance(6) {
        // Seed a legal prefix so some inputs convert successfully.
        let prefix = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n";
        let mut seeded = prefix.as_bytes().to_vec();
        seeded.extend_from_slice(&out);
        return seeded;
    }
    out
}

#[test]
fn fuzz_arbitrary_sse_never_panics() {
    let mut rng = Rng::new(0xF00D_2026_1125);
    let option_sets = [
        ConversionOptions::default(),
        ConversionOptions {
            thinking: ThinkingField::Reasoning,
            ..ConversionOptions::default()
        },
        ConversionOptions {
            thinking: ThinkingField::Drop,
            ..ConversionOptions::default()
        },
        ConversionOptions {
            stream_usage: StreamUsage::Include,
            ..ConversionOptions::default()
        },
        ConversionOptions {
            strict: true,
            ..ConversionOptions::default()
        },
    ];
    let mut failures = Vec::new();
    let mut panics = Vec::new();
    for index in 0..300 {
        let bytes = random_sse_bytes(&mut rng);
        for (from, to) in [(A, O), (O, A)] {
            for (option_index, options) in option_sets.iter().enumerate() {
                let label = format!("#{index} {from:?}->{to:?} opts{option_index}");
                let mut parts: Vec<&[u8]> = Vec::new();
                let mut offset = 0;
                while offset < bytes.len() {
                    let size = rng.below(11) + 1;
                    let end = (offset + size).min(bytes.len());
                    parts.push(&bytes[offset..end]);
                    offset = end;
                }
                if parts.is_empty() {
                    parts.push(&[]);
                }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    convert_stream_parts(from, to, &parts, options)
                }));
                match result {
                    Err(payload) => {
                        panics.push(format!("{label}: PANIC {}", panic_payload(payload)))
                    }
                    Ok(Err(_)) => {}
                    Ok(Ok((output, losses))) => {
                        if let Err(error) = check_stream_shape(to, &output) {
                            failures.push(format!(
                                "{label}: bad stream shape: {error}\noutput: {output:.500}"
                            ));
                        }
                        if let Some(bounds) = check_bounds(&losses) {
                            failures.push(format!("{label}: loss invariant: {bounds}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        panics.is_empty() && failures.is_empty(),
        "SSE fuzz found {} panics and {} shape violations\npanics:\n{}\nviolations:\n{}",
        panics.len(),
        failures.len(),
        panics
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        failures
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ------------------------------------------------------- specific findings

/// FINDING F1: OpenAI `request_too_large` is passed through to an Anthropic
/// error body unchanged, but the Anthropic SDK's ErrorResponse union has no such
/// error type. The conversion must map it to a valid Anthropic type instead.
#[test]
fn sdk_request_too_large_is_a_documented_anthropic_error_type() {
    // The official error reference documents 413 `request_too_large` for the
    // Messages API. anthropic 2.14.0's ErrorResponse union does not yet list
    // it, so the SDK shape validator must not be used as the authority here.
    let source = json!({"error": {"type": "request_too_large", "message": "payload too large"}});
    let output = conv_json(OUT, O, A, &source);
    let target = parse_out(&output);
    assert_eq!(target["error"]["type"], "request_too_large");
}

/// FINDING F2: audio/prediction token losses use invented `/usage/audio_tokens`
/// and `/usage/prediction_tokens` paths instead of the OpenAI source locations.
#[test]
fn sdk_usage_audio_and_prediction_loss_paths_resolve() {
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
            "prompt_tokens_details": {"audio_tokens": 2},
            "completion_tokens_details": {"audio_tokens": 1, "accepted_prediction_tokens": 3, "rejected_prediction_tokens": 4}}
    });
    let output = conv_json(OUT, O, A, &source);
    assert_paths_resolve(&output.losses, &source, "F2 non-stream");

    // The streaming transcoder has its own copies of the same loss paths.
    let usage = json!({
        "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15,
        "prompt_tokens_details": {"audio_tokens": 2},
        "completion_tokens_details": {"audio_tokens": 1, "accepted_prediction_tokens": 3, "rejected_prediction_tokens": 4}
    });
    let stream = format!(
        "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
         data: {}\n\n\
         data: [DONE]\n\n",
        json!({"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m", "choices": [], "usage": usage})
    );
    let (_, losses) = convert_stream(O, A, &stream, 9, &options()).unwrap();
    for loss in &losses {
        if loss.kind == LossKind::Synthesized {
            continue;
        }
        if let Some(rest) = loss.path.strip_prefix("/usage") {
            assert!(
                pointer_resolves(&usage, rest),
                "F2 stream: loss path {} does not resolve in the streamed usage object {usage}",
                loss.path
            );
        }
    }
}

/// FINDING F3: the tool_result tool id loss path uses the Anthropic field name
/// (`tool_use_id`) for an OpenAI source document, where the field is
/// `tool_call_id`.
#[test]
fn sdk_tool_call_id_loss_path_resolves() {
    let source = json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": "q"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call.1", "type": "function", "function": {"name": "f", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "call.1", "content": "r"}
        ]
    });
    let output = conv_json(IN, O, A, &source);
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Invalid && loss.description.contains("tool_use_id")),
        "expected a tool_result id loss: {:#?}",
        output.losses
    );
    assert_paths_resolve(&output.losses, &source, "F3");
}

/// FINDING F4: assistant-content reorder losses use `/content/content`, which
/// does not exist in the Anthropic response source (whose content lives at
/// `/content`).
#[test]
fn sdk_response_reorder_loss_path_resolves() {
    let source = json!({
        "id": "m", "type": "message", "role": "assistant", "model": "m",
        "content": [
            {"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}},
            {"type": "text", "text": "after"}
        ],
        "stop_reason": "tool_use", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    });
    let output = conv_json(OUT, A, O, &source);
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Reordered),
        "expected a reorder loss: {:#?}",
        output.losses
    );
    assert_paths_resolve(&output.losses, &source, "F4");
}

/// FINDING F5: A->O stream losses for constructs inside `content_block` use
/// `/content_block/{index}/...`, but `index` is a sibling of `content_block` in
/// the event, so the path does not point into the source event.
#[test]
fn sdk_stream_tool_input_loss_path_resolves() {
    let start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n";
    let tail = "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let tool = format!(
        "{start}event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":null}}}}\n\n{tail}"
    );
    let citations = format!(
        "{start}event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"x\",\"citations\":[{{\"type\":\"char_location\",\"cited_text\":\"x\",\"document_index\":0,\"document_title\":null,\"start_char_index\":0,\"end_char_index\":1}}]}}}}\n\n{tail}"
    );
    let signature = format!(
        "{start}event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"t\",\"signature\":\"sig\"}}}}\n\n{tail}"
    );
    let long_name = format!(
        "{start}event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"{}\",\"input\":{{}}}}}}\n\n{tail}",
        "n".repeat(90)
    );

    let mut bad_paths = Vec::new();
    for (label, stream) in [
        ("tool input null", tool.as_str()),
        ("text citations", citations.as_str()),
        ("thinking signature", signature.as_str()),
        ("long tool name", long_name.as_str()),
    ] {
        let (_, losses) = convert_stream(A, O, stream, 7, &options()).unwrap();
        let source_events: Vec<Value> = parse_sse(stream)
            .into_iter()
            .filter_map(|(_, data)| serde_json::from_str(&data).ok())
            .collect();
        for loss in &losses {
            if loss.kind == LossKind::Synthesized {
                continue;
            }
            if !source_events
                .iter()
                .any(|event| pointer_resolves(event, &loss.path))
            {
                bad_paths.push((
                    label,
                    loss.path.clone(),
                    loss.kind,
                    loss.description.clone(),
                ));
            }
        }
    }
    assert!(
        bad_paths.is_empty(),
        "F5: stream loss paths do not resolve in any source event: {bad_paths:#?}"
    );
}

/// FINDING F6: O->A stream losses emitted when tool calls are flushed use the
/// OpenAI tool-call `index` as an array position in a synthetic
/// `/choices/0/delta/tool_calls/{index}` path, which does not exist when the
/// tool index differs from its delta array position.
#[test]
fn sdk_stream_tool_call_loss_path_resolves() {
    let stream = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":3,\"id\":\"call.1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (_, losses) = convert_stream(O, A, stream, 7, &options()).unwrap();
    let source_events: Vec<Value> = parse_sse(stream)
        .into_iter()
        .filter_map(|(_, data)| serde_json::from_str(&data).ok())
        .collect();
    let bad: Vec<_> = losses
        .iter()
        .filter(|loss| loss.kind != LossKind::Synthesized)
        .filter(|loss| {
            !source_events
                .iter()
                .any(|event| pointer_resolves(event, &loss.path))
        })
        .map(|loss| (loss.path.clone(), loss.kind, loss.description.clone()))
        .collect();
    assert!(
        bad.is_empty(),
        "F6: stream loss paths do not resolve in any source event: {bad:#?}"
    );
}

/// FINDING F9: an inconsistent OpenAI `usage.total_tokens` is silently discarded
/// when converting to Anthropic (the reverse direction reports recomputation).
#[test]
fn sdk_usage_total_tokens_inconsistency_is_reported() {
    let source = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 999}
    });
    let output = conv_json(OUT, O, A, &source);
    assert!(
        has_loss(
            &output.losses,
            "/usage/total_tokens",
            LossKind::Approximated
        ) || has_loss(&output.losses, "/usage/total_tokens", LossKind::Dropped),
        "F9: inconsistent total_tokens (999 vs derived 15) must be reported, got {:#?}",
        output.losses
    );
}

/// FINDING F10: unchecked u64 additions panic in debug builds when token
/// counters are large. Release builds wrap and emit bogus totals.
#[test]
fn sdk_token_counter_overflow_does_not_panic() {
    let mut failures = Vec::new();
    let max = u64::MAX;
    let response_cases = [
        (
            "cache_write_total",
            A,
            O,
            json!({
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null,
                "usage": {"input_tokens": 1, "output_tokens": 1,
                    "cache_creation": {"ephemeral_5m_input_tokens": max, "ephemeral_1h_input_tokens": 1}}
            }),
        ),
        (
            "cached_plus_write",
            O,
            A,
            json!({
                "id": "c", "object": "chat.completion", "created": 1, "model": "m",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "x"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6,
                    "prompt_tokens_details": {"cached_tokens": max, "cache_write_tokens": 10}}
            }),
        ),
        (
            "derived_total",
            A,
            O,
            json!({
                "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [{"type": "text", "text": "x"}], "stop_reason": "end_turn", "stop_sequence": null,
                "usage": {"input_tokens": max, "output_tokens": max}
            }),
        ),
    ];
    for (label, from, to, body) in response_cases {
        match catch_convert(OUT, from, to, &json(&body)) {
            Err(panic) => failures.push(format!("{label}: panic {panic}")),
            Ok(Err(error)) => failures.push(format!("{label}: conversion error {error}")),
            Ok(Ok(_)) => {}
        }
    }

    // Same arithmetic is reached by the streaming transcoders.
    let anthropic_stream = format!(
        "event: message_start\ndata: {}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type": "message_start", "message": {
            "id": "m", "type": "message", "role": "assistant", "model": "m", "content": [],
            "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 0,
                "cache_creation": {"ephemeral_5m_input_tokens": max, "ephemeral_1h_input_tokens": 1}}
        }})
    );
    let options = ConversionOptions {
        stream_usage: StreamUsage::Include,
        ..ConversionOptions::default()
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        convert_stream(A, O, &anthropic_stream, 9, &options)
    }));
    if let Err(payload) = result {
        failures.push(format!(
            "stream cache_write_total: panic {}",
            panic_payload(payload)
        ));
    }

    let openai_stream = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m", "choices": [],
            "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6,
                "prompt_tokens_details": {"cached_tokens": max, "cache_write_tokens": 10}}})
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        convert_stream(O, A, &openai_stream, 9, &options)
    }));
    if let Err(payload) = result {
        failures.push(format!(
            "stream cached_plus_write: panic {}",
            panic_payload(payload)
        ));
    }

    assert!(
        failures.is_empty(),
        "F10: token counter overflow panics:\n{}",
        failures.join("\n")
    );
}

/// FINDING F11: streamed OpenAI tool arguments are validated but forwarded
/// verbatim, so an Anthropic client receives unparseable `partial_json`. The
/// non-streaming path replaces invalid arguments with `{}`.
#[test]
fn sdk_stream_invalid_tool_arguments_are_sanitized() {
    let nonstream = json!({
        "id": "c", "object": "chat.completion", "created": 1, "model": "m",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": null,
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "f", "arguments": "not json"}}]},
            "finish_reason": "tool_calls"}]
    });
    let output = conv_json(OUT, O, A, &nonstream);
    assert_eq!(
        parse_out(&output)["content"][0]["input"],
        json!({}),
        "non-stream must sanitize"
    );

    let stream = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"not json\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(O, A, stream, 7, &options()).unwrap();
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Invalid),
        "invalid arguments must be reported: {losses:#?}"
    );
    for (_, data) in parse_sse(&output) {
        let event: Value = serde_json::from_str(&data).unwrap();
        if event["delta"]["type"] == "input_json_delta" {
            let partial = event["delta"]["partial_json"].as_str().unwrap();
            let parsed = serde_json::from_str::<Value>(partial);
            assert!(
                parsed.is_ok(),
                "F11: Anthropic clients must receive parseable partial_json, got {partial:?}\nstream:\n{output}"
            );
            assert_eq!(
                parsed.unwrap(),
                json!({}),
                "F11: invalid arguments should be sanitized like the non-stream path"
            );
        }
    }
}

/// FINDING F12: the Anthropic->OpenAI stream transcoder misses reorder losses
/// that the non-streaming encoder reports when thinking follows text/tool_use.
#[test]
fn sdk_stream_reports_thinking_after_text_as_reordered() {
    let stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"a\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"t\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (_, losses) = convert_stream(A, O, stream, 7, &options()).unwrap();
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Reordered),
        "F12: stream must report the thinking-after-text reorder like the non-stream path, got {losses:#?}"
    );
}

/// FINDING F14: an OpenAI stream that finishes without any content produces an
/// Anthropic stream with zero content blocks and no content-synthesis loss,
/// whereas the non-streaming conversion synthesizes an empty text block.
#[test]
fn sdk_stream_empty_completion_matches_nonstream() {
    let stream = concat!(
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(O, A, stream, 7, &options()).unwrap();
    let has_content_block = parse_sse(&output)
        .iter()
        .any(|(_, data)| data.contains("\"content_block_start\""));
    let reports_content_synthesis = losses.iter().any(|loss| {
        loss.kind == LossKind::Synthesized && loss.path == "/choices/0/message/content"
    });
    assert!(
        has_content_block || reports_content_synthesis,
        "F14: empty stream produced no content block and no content-synthesis loss (non-stream synthesizes an empty text block); losses: {losses:#?}\nstream:\n{output}"
    );
}

/// FINDING F13: loss paths do not escape `/` (or `~`) in source object keys, so
/// an unknown field such as `"a/b"` produces `/a/b`, which addresses a nested
/// value rather than the key itself.
#[test]
fn sdk_loss_paths_escape_json_pointer_keys() {
    let source = json!({
        "model": "m", "max_tokens": 1,
        "messages": [{"role": "user", "content": "q"}],
        "a/b": 1,
        "metadata": {"x/y": 2}
    });
    let output = conv_json(IN, O, A, &source);
    assert!(
        output
            .losses
            .iter()
            .any(|loss| loss.kind == LossKind::Dropped && loss.description.contains("a/b")),
        "expected the unknown a/b field to be reported: {:#?}",
        output.losses
    );
    assert_paths_resolve(&output.losses, &source, "F13");
}

/// FINDING F12 (second facet): multiple streamed thinking blocks are merged into
/// one reasoning field without the concatenation loss that the non-streaming
/// path reports.
#[test]
fn sdk_stream_reports_thinking_block_merge() {
    let stream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"a\",\"signature\":\"\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"b\",\"signature\":\"\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (_, losses) = convert_stream(A, O, stream, 7, &options()).unwrap();
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("concatenat")),
        "F12: stream must report merged thinking blocks like the non-stream path, got {losses:#?}"
    );
}
