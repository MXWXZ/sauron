//! OpenAI Chat Completions and Anthropic Messages conformance tests.
//!
//! Expectations derive from the official OpenAI Chat Completions OpenAPI
//! document and Anthropic Messages API reference; the `support` validators
//! check the target wire protocol.

#[path = "support/audit_spec.rs"]
mod audit_spec;
mod support;

use audit_spec as spec;
use audit_spec::compact as body;
use nazgul::{
    ConversionOptions, Direction, Error, Format, Loss, LossKind, MaxTokensField, ReasoningReplay,
    StreamConverter, StreamUsage, ThinkingField, TimestampPolicy, convert, convert_with_options,
};
use serde_json::{Value, json};
use support::{
    convert_input as request, convert_input_with as request_with, convert_output as response,
    convert_output_with, convert_stream as stream, has_loss, json_body,
};

const OAI: Format = Format::OpenAiChatCompletions;
const ANT: Format = Format::AnthropicMessages;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

#[track_caller]
fn assert_loss(losses: &[Loss], path: &str, kind: LossKind) {
    assert!(
        has_loss(losses, path, kind),
        "expected {kind:?} loss at `{path}`; got:\n{}",
        serde_json::to_string_pretty(losses).unwrap()
    );
}

#[track_caller]
fn assert_no_loss_at(losses: &[Loss], path: &str) {
    assert!(
        !losses.iter().any(|loss| loss.path == path),
        "unexpected loss at `{path}`; got:\n{}",
        serde_json::to_string_pretty(losses).unwrap()
    );
}

#[track_caller]
fn assert_loss_mentioning(losses: &[Loss], needle: &str) {
    assert!(
        losses
            .iter()
            .any(|loss| loss.description.contains(needle) || loss.path.contains(needle)),
        "expected a loss mentioning `{needle}`; got:\n{}",
        serde_json::to_string_pretty(losses).unwrap()
    );
}

fn message_contents(target: &Value) -> &[Value] {
    spec::array(spec::field(target, "messages"), "messages")
}

fn message_at<'a>(target: &'a Value, index: usize) -> &'a Value {
    &spec::array(spec::field(target, "messages"), "messages")[index]
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                if part.get("type").and_then(Value::as_str) == Some("text") {
                    part.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(""),
        other => panic!("expected text content, got {}", spec::kind(other)),
    }
}

fn base64_text(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
}

// ---------------------------------------------------------------------------
// OpenAI request -> Anthropic Messages request
// ---------------------------------------------------------------------------

#[test]
fn o2a_request_minimal_synthesizes_required_max_tokens() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({"model":"gpt-5","messages":[{"role":"user","content":"Hello"}]}),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(
        spec::number(spec::field(&target, "max_tokens"), "max_tokens"),
        32_000.0
    );
    assert_loss(&losses, "/max_tokens", LossKind::Synthesized);
    let messages = message_contents(&target);
    assert_eq!(messages.len(), 1);
    assert_eq!(
        text_of(spec::field(&messages[0], "content")),
        "Hello",
        "user text must be preserved"
    );
}

#[test]
fn o2a_request_max_token_fields() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({"model":"gpt-5","max_completion_tokens":77,"messages":[{"role":"user","content":"x"}]}),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(spec::number(spec::field(&target, "max_tokens"), ""), 77.0);
    assert!(
        losses.is_empty(),
        "representable request reported losses: {losses:?}"
    );

    let (target, losses) = request(
        OAI,
        ANT,
        &json!({"model":"gpt-5","max_tokens":88,"messages":[{"role":"user","content":"x"}]}),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(spec::number(spec::field(&target, "max_tokens"), ""), 88.0);
    assert!(losses.is_empty());

    // Both supplied: OpenAI ignores max_tokens when max_completion_tokens is set.
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({"model":"gpt-5","max_completion_tokens":11,"max_tokens":22,"messages":[{"role":"user","content":"x"}]}),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(spec::number(spec::field(&target, "max_tokens"), ""), 11.0);
    assert_loss(&losses, "/max_tokens", LossKind::Dropped);
}

#[test]
fn o2a_request_roles_system_and_developer() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[
                {"role":"developer","content":"dev"},
                {"role":"system","content":[{"type":"text","text":"sys"}]},
                {"role":"user","content":"u1"},
                {"role":"system","content":"mid"},
                {"role":"assistant","content":"a"},
                {"role":"user","content":"u2"}
            ]
        }),
    );
    spec::validate_anthropic_request(&target);
    let system = spec::array(spec::field(&target, "system"), "system");
    assert_eq!(
        system.len(),
        2,
        "leading developer+system become top-level system"
    );
    assert_eq!(spec::string(spec::field(&system[0], "text"), ""), "dev");
    let messages = message_contents(&target);
    assert_eq!(
        messages.len(),
        4,
        "mid-conversation system message is preserved"
    );
    assert_eq!(
        spec::string(spec::field(&messages[1], "role"), ""),
        "system"
    );
    assert!(
        !has_loss(&losses, "/messages/3/role", LossKind::Dropped),
        "an Anthropic system-role message can represent a mid-conversation system turn"
    );
    assert_loss(&losses, "/messages/0/role", LossKind::Approximated);
}

#[test]
fn o2a_request_message_names_are_reported() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[
                {"role":"system","name":"s","content":"sys"},
                {"role":"user","name":"u","content":"hi"},
                {"role":"assistant","name":"a","content":"hello"}
            ]
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_loss(&losses, "/messages/0/name", LossKind::Dropped);
    assert_loss(&losses, "/messages/1/name", LossKind::Dropped);
    assert_loss(&losses, "/messages/2/name", LossKind::Dropped);
}

#[test]
fn o2a_request_content_parts() {
    let payload = json!({
        "model":"gpt-5",
        "max_tokens":64,
        "messages":[{"role":"user","content":[
            {"type":"text","text":"describe"},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo="}},
            {"type":"image_url","image_url":{"url":"https://example.com/a.jpg","detail":"high"}},
            {"type":"file","file":{"filename":"doc.pdf","file_data":"data:application/pdf;base64,JVBERi0="}},
            {"type":"file","file":{"filename":"notes.txt","file_data":format!("data:text/plain;base64,{}", base64_text("hello"))}},
            {"type":"file","file":{"filename":"pic.png","file_id":"file_123"}},
            {"type":"input_audio","input_audio":{"data":"AAA=","format":"wav"}}
        ]}]
    });
    let (target, losses) = request(OAI, ANT, &payload);
    spec::validate_anthropic_request(&target);
    let content = spec::array(spec::field(message_at(&target, 0), "content"), "content");
    assert_eq!(content.len(), 6, "audio has no Anthropic representation");
    assert_eq!(spec::string(spec::field(&content[1], "type"), ""), "image");
    assert_eq!(
        spec::string(
            spec::field(spec::field(&content[1], "source"), "media_type"),
            ""
        ),
        "image/png"
    );
    assert_eq!(spec::string(spec::field(&content[2], "type"), ""), "image");
    assert_eq!(
        spec::string(spec::field(spec::field(&content[2], "source"), "type"), ""),
        "url"
    );
    assert_eq!(
        spec::string(spec::field(&content[3], "type"), ""),
        "document"
    );
    assert_eq!(
        spec::string(spec::field(&content[3], "title"), ""),
        "doc.pdf"
    );
    assert_eq!(
        spec::string(spec::field(&content[4], "type"), ""),
        "document"
    );
    assert_eq!(
        spec::string(spec::field(spec::field(&content[4], "source"), "type"), ""),
        "text"
    );
    assert_eq!(spec::string(spec::field(&content[5], "type"), ""), "image");
    assert_loss(
        &losses,
        "/messages/0/content/2/image_url/detail",
        LossKind::Dropped,
    );
    assert_loss(
        &losses,
        "/messages/0/content/6/input_audio",
        LossKind::Dropped,
    );
}

#[test]
fn o2a_request_file_data_non_data_url_is_reported() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[{"role":"user","content":[
                {"type":"file","file":{"filename":"notes.txt","file_data":base64_text("plain")}}
            ]}]
        }),
    );
    spec::validate_anthropic_request(&target);
    let content = spec::array(spec::field(message_at(&target, 0), "content"), "content");
    assert_eq!(
        spec::string(spec::field(&content[0], "type"), ""),
        "document"
    );
    assert_eq!(
        spec::string(spec::field(spec::field(&content[0], "source"), "data"), ""),
        "plain"
    );
    assert_loss(
        &losses,
        "/messages/0/content/0/file/file_data",
        LossKind::Approximated,
    );
}

#[test]
fn o2a_request_tools() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[{"role":"user","content":"hi"}],
            "tools":[
                {"type":"function","function":{"name":"get_weather","description":"d","parameters":{"type":"object","properties":{"city":{"type":"string"}}},"strict":true}},
                {"type":"function","function":{"name":"no_params"}},
                {"type":"custom","custom":{"name":"code","description":"raw","format":{"type":"grammar","syntax":"lark","definition":"x"}}}
            ],
            "tool_choice":{"type":"function","function":{"name":"get_weather"}},
            "parallel_tool_calls":false
        }),
    );
    spec::validate_anthropic_request(&target);
    let tools = spec::array(spec::field(&target, "tools"), "tools");
    assert_eq!(tools.len(), 3);
    assert_eq!(
        spec::string(spec::field(&tools[0], "name"), ""),
        "get_weather"
    );
    assert_eq!(spec::boolean(spec::field(&tools[0], "strict"), ""), true);
    let choice = spec::field(&target, "tool_choice");
    assert_eq!(spec::string(spec::field(choice, "type"), ""), "tool");
    assert_eq!(spec::string(spec::field(choice, "name"), ""), "get_weather");
    assert_eq!(
        spec::boolean(spec::field(choice, "disable_parallel_tool_use"), ""),
        true
    );
    assert_loss(
        &losses,
        "/tools/1/function/parameters",
        LossKind::Synthesized,
    );
    assert_loss_mentioning(&losses, "custom tool");
    assert_loss_mentioning(&losses, "format");
}

#[test]
fn o2a_request_tool_choice_variants() {
    // allowed_tools cannot be represented by Anthropic's tool_choice union.
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":32,
            "messages":[{"role":"user","content":"x"}],
            "tools":[{"type":"function","function":{"name":"a","parameters":{"type":"object"}}},
                     {"type":"function","function":{"name":"b","parameters":{"type":"object"}}}],
            "tool_choice":{"type":"allowed_tools","allowed_tools":{"mode":"auto","tools":[{"type":"function","function":{"name":"a"}}]}}
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(
        spec::string(spec::field(spec::field(&target, "tool_choice"), "type"), ""),
        "auto"
    );
    assert_loss(&losses, "/tool_choice", LossKind::Dropped);

    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":32,
            "messages":[{"role":"user","content":"x"}],
            "functions":[{"name":"legacy","parameters":{"type":"object"}}],
            "function_call":{"name":"legacy"}
        }),
    );
    spec::validate_anthropic_request(&target);
    let tools = spec::array(spec::field(&target, "tools"), "tools");
    assert_eq!(spec::string(spec::field(&tools[0], "name"), ""), "legacy");
    assert_eq!(
        spec::string(spec::field(spec::field(&target, "tool_choice"), "type"), ""),
        "tool"
    );
    assert_loss(&losses, "/functions", LossKind::Approximated);
    assert_loss(&losses, "/function_call", LossKind::Approximated);
}

#[test]
fn o2a_request_tool_call_ids_and_arguments() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[
                {"role":"user","content":"hi"},
                {"role":"assistant","content":null,"tool_calls":[
                    {"id":"call.a:b","type":"function","function":{"name":"f","arguments":"{\"x\":1}"}},
                    {"id":"call_ok","type":"function","function":{"name":"g","arguments":"not json"}}
                ]},
                {"role":"tool","tool_call_id":"call.a:b","content":"one"},
                {"role":"tool","tool_call_id":"call_ok","content":"two"}
            ]
        }),
    );
    spec::validate_anthropic_request(&target);
    let messages = message_contents(&target);
    let call_id = spec::string(
        spec::field(
            &spec::array(spec::field(&messages[1], "content"), "")[0],
            "id",
        ),
        "",
    );
    assert!(
        call_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
        "tool_use.id must be sanitized to the Anthropic alphabet, got `{call_id}`"
    );
    let input = spec::field(
        &spec::array(spec::field(&messages[1], "content"), "")[0],
        "input",
    );
    assert_eq!(spec::number(spec::field(input, "x"), ""), 1.0);
    assert_loss_mentioning(&losses, "arguments");
    assert_loss_mentioning(&losses, "sanitized");
}

#[test]
fn o2a_request_orphan_tool_result_must_not_produce_invalid_target() {
    let payload = json!({
        "model":"gpt-5",
        "max_tokens":64,
        "messages":[
            {"role":"user","content":"hi"},
            {"role":"tool","tool_call_id":"call_missing","content":"result"}
        ]
    });
    match convert(Direction::Input, OAI, ANT, &body(&payload)) {
        Err(_) => {}
        Ok(output) => {
            let target: Value = json_body(&output);
            spec::validate_anthropic_request(&target);
            assert!(
                output
                    .losses
                    .iter()
                    .any(|loss| loss.description.contains("tool_result")),
                "dropping an orphan tool_result must be reported"
            );
        }
    }
}

#[test]
fn o2a_request_tool_use_without_result_must_not_produce_invalid_target() {
    let payload = json!({
        "model":"gpt-5",
        "max_tokens":64,
        "messages":[
            {"role":"user","content":"hi"},
            {"role":"assistant","content":null,"tool_calls":[
                {"id":"call_1","type":"function","function":{"name":"f","arguments":"{}"}}
            ]},
            {"role":"user","content":"never mind"}
        ]
    });
    match convert(Direction::Input, OAI, ANT, &body(&payload)) {
        Err(_) => {}
        Ok(output) => {
            let target: Value = json_body(&output);
            spec::validate_anthropic_request(&target);
            assert!(
                output
                    .losses
                    .iter()
                    .any(|loss| loss.description.contains("tool_use")),
                "an unanswered tool_use must be reported"
            );
        }
    }
}

#[test]
fn o2a_request_reasoning_replay() {
    let payload = json!({
        "model":"gpt-5",
        "max_tokens":64,
        "messages":[
            {"role":"user","content":"q"},
            {"role":"assistant","content":"answer","reasoning_content":"because"}
        ]
    });

    let (target, losses) = request(OAI, ANT, &payload);
    spec::validate_anthropic_request(&target);
    let content = spec::array(spec::field(message_at(&target, 1), "content"), "");
    assert_eq!(
        content.len(),
        1,
        "default ReasoningReplay::Drop must drop reasoning"
    );
    assert_loss(&losses, "/messages/1/reasoning_content", LossKind::Dropped);

    let options = ConversionOptions {
        reasoning_replay: ReasoningReplay::UnsignedThinking,
        ..ConversionOptions::default()
    };
    let (target, losses) = request_with(OAI, ANT, &payload, &options);
    spec::validate_anthropic_request(&target);
    let content = spec::array(spec::field(message_at(&target, 1), "content"), "");
    assert_eq!(
        spec::string(spec::field(&content[0], "type"), ""),
        "thinking"
    );
    assert_eq!(
        spec::string(spec::field(&content[0], "thinking"), ""),
        "because"
    );
    assert_eq!(spec::string(spec::field(&content[0], "signature"), ""), "");
    assert_loss_mentioning(&losses, "signature");
}

#[test]
fn o2a_request_unsupported_fields_are_reported() {
    let payload = json!({
        "model":"gpt-5",
        "max_tokens":64,
        "messages":[{"role":"user","content":"x"}],
        "n":2,
        "seed":7,
        "frequency_penalty":0.5,
        "presence_penalty":-1.0,
        "logprobs":true,
        "top_logprobs":5,
        "logit_bias":{"42":1},
        "prediction":{"type":"content","content":"p"},
        "audio":{"voice":"alloy","format":"mp3"},
        "modalities":["text","audio"],
        "verbosity":"high",
        "web_search_options":{},
        "safety_identifier":"sid",
        "prompt_cache_key":"pck",
        "moderation":{},
        "store":true
    });
    let (target, losses) = request(OAI, ANT, &payload);
    spec::validate_anthropic_request(&target);
    for path in [
        "/n",
        "/seed",
        "/frequency_penalty",
        "/presence_penalty",
        "/logprobs",
        "/top_logprobs",
        "/logit_bias",
        "/prediction",
        "/audio",
        "/modalities",
        "/verbosity",
        "/safety_identifier",
        "/prompt_cache_key",
        "/moderation",
        "/store",
    ] {
        assert!(
            losses.iter().any(|loss| loss.path == path),
            "expected a loss for unsupported field `{path}`; got:\n{}",
            serde_json::to_string_pretty(&losses).unwrap()
        );
    }
}

#[test]
fn o2a_request_defaults_are_not_reported_as_losses() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "n":1,
            "seed":null,
            "frequency_penalty":0,
            "presence_penalty":0.0,
            "logprobs":false,
            "top_logprobs":0,
            "store":false,
            "modalities":["text"],
            "stream_options":{"include_usage":true}
        }),
    );
    spec::validate_anthropic_request(&target);
    assert!(
        losses.is_empty(),
        "representable/default fields reported losses:\n{}",
        serde_json::to_string_pretty(&losses).unwrap()
    );
}

#[test]
fn o2a_request_response_format() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "response_format":{"type":"json_object"}
        }),
    );
    spec::validate_anthropic_request(&target);
    // Arbitrary-key objects cannot be represented by Anthropic structured outputs.
    assert!(
        target
            .get("output_config")
            .and_then(|config| config.get("format"))
            .is_none(),
        "{target}"
    );
    assert_loss(&losses, "/response_format", LossKind::Dropped);

    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "response_format":{"type":"json_schema","json_schema":{
                "name":"out","description":"desc","strict":false,
                "schema":{"type":"object","properties":{"a":{"type":"string"}}}
            }}
        }),
    );
    spec::validate_anthropic_request(&target);
    let format = spec::field(spec::field(&target, "output_config"), "format");
    assert_eq!(spec::string(spec::field(format, "type"), ""), "json_schema");
    assert!(
        format.get("name").is_none(),
        "Anthropic output_config.format has no schema name"
    );
    assert_loss(
        &losses,
        "/response_format/json_schema/name",
        LossKind::Dropped,
    );
    assert_loss(
        &losses,
        "/response_format/json_schema/description",
        LossKind::Dropped,
    );
    assert_loss(
        &losses,
        "/response_format/json_schema/strict",
        LossKind::Approximated,
    );
}

#[test]
fn o2a_request_metadata_user_and_service_tier() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "user":"user-1",
            "metadata":{"user_id":"user-1","trace":"t"},
            "service_tier":"auto"
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(
        spec::string(spec::field(spec::field(&target, "metadata"), "user_id"), ""),
        "user-1"
    );
    assert_eq!(
        spec::string(spec::field(&target, "service_tier"), ""),
        "auto"
    );
    assert_no_loss_at(&losses, "/metadata/user_id");
    assert_loss(&losses, "/metadata/trace", LossKind::Dropped);

    let (_, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "user":"a","metadata":{"user_id":"b"}
        }),
    );
    assert_loss(&losses, "/metadata/user_id", LossKind::Dropped);

    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "service_tier":"flex"
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(
        spec::string(spec::field(&target, "service_tier"), ""),
        "standard_only"
    );
    assert_loss(&losses, "/service_tier", LossKind::Approximated);
}

#[test]
fn o2a_request_cache_options() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":64,
            "messages":[{"role":"user","content":[
                {"type":"text","text":"cached","prompt_cache_breakpoint":{"mode":"explicit","ttl":"30m"}}
            ]}],
            "prompt_cache_options":{"mode":"implicit","ttl":"30m"}
        }),
    );
    spec::validate_anthropic_request(&target);
    // The last cacheable block already has an explicit breakpoint, so the
    // automatic breakpoint is omitted (emitting both can produce a TTL 400).
    assert!(target.get("cache_control").is_none(), "{target}");
    let block = &spec::array(spec::field(message_at(&target, 0), "content"), "")[0];
    assert_eq!(
        spec::string(spec::field(spec::field(block, "cache_control"), "ttl"), ""),
        "1h"
    );
    assert_loss(
        &losses,
        "/messages/0/content/0/prompt_cache_breakpoint",
        LossKind::Approximated,
    );
}

#[test]
fn o2a_request_unknown_and_null_fields() {
    let (target, losses) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5",
            "max_tokens":64,
            "messages":[{"role":"user","content":"x"}],
            "temperature":null,
            "top_p":null,
            "stop":null,
            "tools":null,
            "tool_choice":null,
            "response_format":null,
            "metadata":null,
            "user":null,
            "unknown_field":{"a":1}
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_loss(&losses, "/unknown_field", LossKind::Dropped);
    assert_eq!(
        losses
            .iter()
            .filter(|loss| loss.path == "/unknown_field")
            .count(),
        1
    );
    for path in [
        "/temperature",
        "/top_p",
        "/stop",
        "/tools",
        "/tool_choice",
        "/response_format",
        "/metadata",
        "/user",
    ] {
        assert_no_loss_at(&losses, path);
    }
}

// ---------------------------------------------------------------------------
// Anthropic Messages request -> OpenAI request
// ---------------------------------------------------------------------------

#[test]
fn a2o_request_basic_and_max_token_field() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":321,
        "system":"be brief",
        "messages":[
            {"role":"user","content":"Hello"},
            {"role":"user","content":"Hi"}
        ]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    assert_eq!(
        spec::string(spec::field(&target, "model"), ""),
        "claude-opus-5"
    );
    assert_eq!(
        spec::number(spec::field(&target, "max_completion_tokens"), ""),
        321.0
    );
    let messages = message_contents(&target);
    assert_eq!(
        spec::string(spec::field(&messages[0], "role"), ""),
        "system"
    );
    assert_eq!(text_of(spec::field(&messages[0], "content")), "be brief");
    assert!(
        losses.is_empty(),
        "representable request reported losses: {losses:?}"
    );

    let options = ConversionOptions {
        max_tokens_field: MaxTokensField::MaxTokens,
        ..ConversionOptions::default()
    };
    let (target, _) = request_with(ANT, OAI, &payload, &options);
    spec::validate_openai_request(&target);
    assert_eq!(spec::number(spec::field(&target, "max_tokens"), ""), 321.0);
}

#[test]
fn a2o_request_rejects_missing_required_fields() {
    for payload in [
        json!({"model":"m","messages":[{"role":"user","content":"x"}]}),
        json!({"model":"m","max_tokens":1}),
        json!({"model":"m","max_tokens":1,"messages":[]}),
    ] {
        let error = convert(Direction::Input, ANT, OAI, &body(&payload)).unwrap_err();
        assert!(
            matches!(error, Error::InvalidBody { .. }),
            "expected InvalidBody, got {error:?}"
        );
    }
}

#[test]
fn a2o_request_images_and_documents() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[{"role":"user","content":[
            {"type":"text","text":"look"},
            {"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"AAAA"},"cache_control":{"type":"ephemeral","ttl":"5m"}},
            {"type":"image","source":{"type":"url","url":"https://example.com/x.png"},"transformations":{"oversized_image":"downsize"}},
            {"type":"image","source":{"type":"file","file_id":"file_img"}},
            {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="},"title":"a.pdf","context":"ctx","citations":{"enabled":true}},
            {"type":"document","source":{"type":"text","media_type":"text/plain","data":"plain"}},
            {"type":"document","source":{"type":"content","content":[{"type":"text","text":"one"},{"type":"image","source":{"type":"url","url":"https://example.com/i.png"}}]}},
            {"type":"document","source":{"type":"url","url":"https://example.com/a.pdf"}},
            {"type":"document","source":{"type":"file","file_id":"file_doc"}},
            {"type":"search_result","source":"web","title":"r","content":[{"type":"text","text":"hit"}]}
        ]}]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    let parts = spec::array(spec::field(message_at(&target, 0), "content"), "");
    assert!(parts.iter().any(|part| {
        part.get("type").and_then(Value::as_str) == Some("image_url")
            && part["image_url"]["url"].as_str() == Some("data:image/jpeg;base64,AAAA")
    }));
    assert!(!parts.iter().any(|part| {
        part["type"] == "file" && part["file"]["file_id"].as_str() == Some("file_img")
    }));
    assert_loss_mentioning(&losses, "image reference");
    assert!(parts.iter().any(|part| {
        part["type"] == "image_url" && part["image_url"]["url"] == "https://example.com/x.png"
    }));
    assert!(parts.iter().any(|part| {
        part["type"] == "file"
            && part["file"]["file_data"]
                .as_str()
                .is_some_and(|data| data.starts_with("data:application/pdf;base64,"))
    }));
    assert!(
        parts
            .iter()
            .any(|part| { part["type"] == "text" && part["text"] == "plain" })
    );
    assert_loss_mentioning(&losses, "transformations");
    assert_loss_mentioning(&losses, "context");
    assert_loss_mentioning(&losses, "citation");
    assert_loss_mentioning(&losses, "URL document");
    assert_loss_mentioning(&losses, "search_result");
    // The content document is flattened but must keep both child parts.
    assert_eq!(
        parts
            .iter()
            .filter(
                |part| part.get("type").and_then(Value::as_str) == Some("text")
                    || part.get("type").and_then(Value::as_str) == Some("image_url")
            )
            .count()
            >= 2,
        true
    );
}

#[test]
fn a2o_request_tools_and_tool_choice() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[{"role":"user","content":"x"}],
        "tools":[
            {"name":"plain","description":"d","input_schema":{"type":"object","properties":{}}},
            {"type":"custom","name":"custom","description":"c","input_schema":{"type":"object","properties":{}},"strict":true},
            {"type":"web_search_20250305","name":"web_search","max_uses":3}
        ],
        "tool_choice":{"type":"any","disable_parallel_tool_use":true}
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    let tools = spec::array(spec::field(&target, "tools"), "tools");
    assert_eq!(
        tools.len(),
        2,
        "server tools have no Chat Completions equivalent"
    );
    assert_eq!(tools[0]["function"]["name"], "plain");
    assert_eq!(tools[1]["function"]["name"], "custom");
    assert_eq!(tools[1]["function"]["strict"], true);
    assert!(
        target.get("web_search_options").is_some(),
        "hosted web search should map to Chat web_search_options: {target}"
    );
    assert_eq!(spec::field(&target, "tool_choice"), "required");
    assert_eq!(spec::field(&target, "parallel_tool_calls"), false);
    assert_loss(&losses, "/tools/2/max_uses", LossKind::Dropped);
}

#[test]
fn a2o_request_tool_cache_control_is_reported() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[{"role":"user","content":"x"}],
        "tools":[{"name":"t","input_schema":{"type":"object"},"cache_control":{"type":"ephemeral"}}]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    assert_loss(&losses, "/tools/0/cache_control", LossKind::Dropped);
}

#[test]
fn a2o_request_thinking_and_output_config() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":4096,
        "messages":[{"role":"user","content":"x"}],
        "thinking":{"type":"enabled","budget_tokens":2048,"display":"summarized"},
        "output_config":{"effort":"high","format":{"type":"json_schema","schema":{"type":"object","properties":{}}}}
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    assert_eq!(spec::field(&target, "reasoning_effort"), "high");
    let format = spec::field(&target, "response_format");
    assert_eq!(spec::field(format, "type"), "json_schema");
    assert_eq!(spec::field(format, "json_schema")["strict"], true);
    assert!(spec::field(format, "json_schema")["name"].is_string());
    assert_loss_mentioning(&losses, "thinking");
    assert_loss_mentioning(&losses, "mode");
    assert_loss(&losses, "/thinking/budget_tokens", LossKind::Dropped);

    let (target, losses) = request(
        ANT,
        OAI,
        &json!({
            "model":"claude-opus-5","max_tokens":100,
            "messages":[{"role":"user","content":"x"}],
            "thinking":{"type":"disabled"}
        }),
    );
    spec::validate_openai_request(&target);
    assert_eq!(spec::field(&target, "reasoning_effort"), "none");
    assert!(
        losses.is_empty(),
        "disabled thinking maps to reasoning_effort none: {losses:?}"
    );

    let (target, losses) = request(
        ANT,
        OAI,
        &json!({
            "model":"claude-opus-5","max_tokens":100,
            "messages":[{"role":"user","content":"x"}],
            "thinking":{"type":"adaptive","display":"omitted"}
        }),
    );
    spec::validate_openai_request(&target);
    assert!(target.get("reasoning_effort").is_none());
    assert_loss_mentioning(&losses, "adaptive");
    assert_loss_mentioning(&losses, "display");
}

#[test]
fn a2o_request_cache_metadata_and_service() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[{"role":"user","content":[
            {"type":"text","text":"cached","cache_control":{"type":"ephemeral","ttl":"1h"}}
        ]}],
        "metadata":{"user_id":"user-9"},
        "service_tier":"standard_only",
        "speed":"fast",
        "cache_control":{"type":"ephemeral","ttl":"5m"},
        "container":"c1",
        "diagnostics":{"previous_message_id":"m0"},
        "inference_geo":"us",
        "mcp_servers":[{"type":"url","url":"https://example.com"}],
        "context_management":{"edits":[]}
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    assert_eq!(spec::field(&target, "user"), "user-9");
    assert_eq!(spec::field(&target, "service_tier"), "fast");
    let options = spec::field(&target, "prompt_cache_options");
    assert_eq!(options["mode"], "implicit");
    assert_eq!(options["ttl"], "30m");
    let part = &spec::array(spec::field(message_at(&target, 0), "content"), "")[0];
    assert_eq!(part["prompt_cache_breakpoint"]["ttl"], "12h");
    for needle in [
        "container",
        "diagnostics",
        "inference_geo",
        "mcp_servers",
        "context_management",
        "service tier",
    ] {
        assert_loss_mentioning(&losses, needle);
    }
}

#[test]
fn a2o_request_tool_name_and_id_sanitization() {
    let long_name = "a".repeat(80);
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[
            {"role":"user","content":"x"},
            {"role":"assistant","content":[
                {"type":"tool_use","id":"toolu.bad:id","name":long_name,"input":{"k":"v"}}
            ]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu.bad:id","content":"r"}
            ]}
        ],
        "tools":[{"name":long_name,"input_schema":{"type":"object"}}]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    let tools = spec::array(spec::field(&target, "tools"), "tools");
    let function_name = spec::string(spec::field(spec::field(&tools[0], "function"), "name"), "");
    assert!(function_name.len() <= 64);
    let messages = message_contents(&target);
    let call = &spec::array(spec::field(&messages[1], "tool_calls"), "")[0];
    assert_eq!(
        spec::string(spec::field(spec::field(call, "function"), "name"), ""),
        function_name,
        "tool_use name and tool definition must sanitize identically"
    );
    let call_id = spec::string(spec::field(call, "id"), "");
    let tool_message = &messages[2];
    assert_eq!(
        spec::string(spec::field(tool_message, "tool_call_id"), ""),
        call_id
    );
    assert_loss_mentioning(&losses, "64-character");
    assert_no_loss_at(&losses, "/messages/1/content/0/id");
}

#[test]
fn a2o_request_tool_result_content_variants() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":100,
        "messages":[
            {"role":"user","content":"x"},
            {"role":"assistant","content":[
                {"type":"tool_use","id":"t1","name":"f","input":{}},
                {"type":"tool_use","id":"t2","name":"f","input":{}}
            ]},
            {"role":"user","content":[
                {"type":"tool_result","tool_use_id":"t1","content":[
                    {"type":"text","text":"ok"},
                    {"type":"image","source":{"type":"url","url":"https://example.com/i.png"}}
                ],"is_error":true},
                {"type":"tool_result","tool_use_id":"t2","content":"plain"}
            ]}
        ]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    let messages = message_contents(&target);
    let tool_one = messages
        .iter()
        .find(|message| message.get("tool_call_id").and_then(Value::as_str) == Some("t1"))
        .expect("tool message for t1");
    assert_eq!(text_of(spec::field(tool_one, "content")), "ok");
    assert_loss_mentioning(&losses, "is_error");
    assert_loss_mentioning(&losses, "image");
}

#[test]
fn a2o_request_top_k_is_reported_but_sampling_is_forwarded() {
    // Current Anthropic docs no longer list temperature/top_p/top_k; this is a
    // compatibility probe rather than an authoritative mapping.
    let (target, losses) = request(
        ANT,
        OAI,
        &json!({
            "model":"claude-opus-5","max_tokens":100,
            "messages":[{"role":"user","content":"x"}],
            "temperature":0.5,
            "top_p":0.9,
            "top_k":40,
            "stop_sequences":["END"]
        }),
    );
    spec::validate_openai_request(&target);
    assert_eq!(spec::field(&target, "temperature"), 0.5);
    assert_eq!(spec::field(&target, "top_p"), 0.9);
    assert_eq!(spec::field(&target, "stop"), &json!(["END"]));
    assert_loss(&losses, "/top_k", LossKind::Dropped);
}

#[test]
fn a2o_request_null_optional_fields() {
    let (target, losses) = request(
        ANT,
        OAI,
        &json!({
            "model":"claude-opus-5","max_tokens":100,
            "messages":[{"role":"user","content":"x"}],
            "system":null,"tools":null,"tool_choice":null,"thinking":null,
            "output_config":null,"metadata":null,"cache_control":null,
            "service_tier":null,"stop_sequences":null,"speed":null
        }),
    );
    spec::validate_openai_request(&target);
    assert!(
        losses.is_empty(),
        "null fields are absence, not losses: {losses:?}"
    );
}

// ---------------------------------------------------------------------------
// OpenAI response -> Anthropic response
// ---------------------------------------------------------------------------

#[test]
fn o2a_response_basic_and_usage_math() {
    let payload = json!({
        "id":"chatcmpl-1",
        "object":"chat.completion",
        "created":1700000000,
        "model":"gpt-5",
        "choices":[{"index":0,"message":{"role":"assistant","content":"Hi"},"finish_reason":"stop","logprobs":null}],
        "usage":{
            "prompt_tokens":10,
            "completion_tokens":5,
            "total_tokens":15,
            "prompt_tokens_details":{"cached_tokens":2,"cache_write_tokens":1},
            "completion_tokens_details":{"reasoning_tokens":3}
        },
        "service_tier":"default",
        "system_fingerprint":"fp_1"
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    assert_eq!(spec::string(spec::field(&target, "id"), ""), "chatcmpl-1");
    let content = spec::array(spec::field(&target, "content"), "content");
    assert_eq!(spec::string(spec::field(&content[0], "text"), ""), "Hi");
    assert_eq!(
        spec::string(spec::field(&target, "stop_reason"), ""),
        "end_turn"
    );
    let usage = spec::field(&target, "usage");
    assert_eq!(spec::number(spec::field(usage, "input_tokens"), ""), 7.0);
    assert_eq!(spec::number(spec::field(usage, "output_tokens"), ""), 5.0);
    assert_eq!(
        spec::number(spec::field(usage, "cache_read_input_tokens"), ""),
        2.0
    );
    assert_eq!(
        spec::number(spec::field(usage, "cache_creation_input_tokens"), ""),
        1.0
    );
    assert_eq!(
        spec::number(
            spec::field(
                spec::field(usage, "output_tokens_details"),
                "thinking_tokens"
            ),
            ""
        ),
        3.0
    );
    assert_loss(&losses, "/created", LossKind::Dropped);
    assert_loss(&losses, "/system_fingerprint", LossKind::Dropped);
}

#[test]
fn o2a_response_multiple_choices_and_logprobs() {
    let payload = json!({
        "id":"c","object":"chat.completion","created":1,"model":"m",
        "choices":[
            {"index":0,"message":{"role":"assistant","content":"a"},"finish_reason":"stop","logprobs":{"content":[{"token":"a","logprob":-1.0,"bytes":[97],"top_logprobs":[]}],"refusal":null}},
            {"index":1,"message":{"role":"assistant","content":"b"},"finish_reason":"stop","logprobs":null}
        ],
        "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    let content = spec::array(spec::field(&target, "content"), "content");
    assert_eq!(content.len(), 1);
    assert_eq!(spec::string(spec::field(&content[0], "text"), ""), "a");
    assert!(
        losses.iter().any(|loss| loss.path == "/choices/1"),
        "dropped choice must be reported"
    );
    assert!(
        losses.iter().any(|loss| loss.path == "/choices/0/logprobs"),
        "dropped logprobs must be reported"
    );
}

#[test]
fn o2a_response_refusal_annotations_audio_and_function_call() {
    let payload = json!({
        "id":"c","object":"chat.completion","created":1,"model":"m",
        "choices":[{"index":0,"message":{
            "role":"assistant",
            "content":"text",
            "refusal":"cannot",
            "annotations":[{"type":"url_citation","url_citation":{"url":"https://x","title":"t","start_index":0,"end_index":1}}],
            "audio":{"id":"a","expires_at":1,"data":"AA==","transcript":"tr"},
            "function_call":{"name":"legacy","arguments":"{\"a\":1}"}
        },"finish_reason":"function_call","logprobs":null}],
        "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    let content = spec::array(spec::field(&target, "content"), "content");
    let types: Vec<&str> = content
        .iter()
        .map(|block| spec::string(spec::field(block, "type"), ""))
        .collect();
    assert!(types.contains(&"text"));
    assert!(types.contains(&"tool_use"));
    assert_loss_mentioning(&losses, "annotations");
    assert_loss_mentioning(&losses, "audio");
    assert_loss_mentioning(&losses, "function_call");
    assert_eq!(
        spec::string(spec::field(&target, "stop_reason"), ""),
        "tool_use"
    );
}

#[test]
fn o2a_response_usage_breakdown_losses() {
    let payload = json!({
        "id":"c","object":"chat.completion","created":1,"model":"m",
        "choices":[{"index":0,"message":{"role":"assistant","content":"a"},"finish_reason":"stop","logprobs":null}],
        "usage":{
            "prompt_tokens":20,
            "completion_tokens":9,
            "total_tokens":29,
            "prompt_tokens_details":{"cached_tokens":1,"audio_tokens":2,"text_tokens":10,"image_tokens":3},
            "completion_tokens_details":{"reasoning_tokens":1,"audio_tokens":2,"accepted_prediction_tokens":3,"rejected_prediction_tokens":4,"text_tokens":5}
        }
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    assert_loss(
        &losses,
        "/usage/prompt_tokens_details/text_tokens",
        LossKind::Dropped,
    );
    assert_loss(
        &losses,
        "/usage/prompt_tokens_details/image_tokens",
        LossKind::Dropped,
    );
    assert_loss(
        &losses,
        "/usage/completion_tokens_details/text_tokens",
        LossKind::Dropped,
    );
    assert_loss_mentioning(&losses, "audio");
    assert_loss_mentioning(&losses, "prediction");
}

#[test]
fn o2a_response_finish_reason_mapping() {
    let cases = [
        ("stop", "end_turn", 0usize),
        ("length", "max_tokens", 0),
        ("tool_calls", "tool_use", 0),
        ("content_filter", "refusal", 1),
        ("function_call", "tool_use", 1),
    ];
    for (reason, expected, minimum_losses) in cases {
        let message = if matches!(reason, "tool_calls" | "function_call") {
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "f", "arguments": "{}"}
                }]
            })
        } else {
            json!({"role": "assistant", "content": "a"})
        };
        let payload = json!({
            "id":"c","object":"chat.completion","created":1,"model":"m",
            "choices":[{"index":0,"message":message,"finish_reason":reason,"logprobs":null}],
            "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
        });
        let (target, losses) = response(OAI, ANT, &payload);
        spec::validate_anthropic_response(&target);
        assert_eq!(
            spec::string(spec::field(&target, "stop_reason"), ""),
            expected,
            "finish_reason {reason}"
        );
        assert!(
            losses.len() >= minimum_losses,
            "finish_reason {reason} produced too few losses: {losses:?}"
        );
    }

    let payload = json!({
        "id":"c","object":"chat.completion","created":1,"model":"m",
        "choices":[{"index":0,"message":{"role":"assistant","content":"a"},"finish_reason":null,"logprobs":null}],
        "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    assert_eq!(
        spec::string(spec::field(&target, "stop_reason"), ""),
        "end_turn"
    );
    assert_loss(&losses, "/choices/0/finish_reason", LossKind::Synthesized);
}

#[test]
fn o2a_response_reasoning_becomes_thinking() {
    let payload = json!({
        "id":"c","object":"chat.completion","created":1,"model":"m",
        "choices":[{"index":0,"message":{"role":"assistant","content":"answer","reasoning_content":"thinking"},"finish_reason":"stop","logprobs":null}],
        "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
    });
    let (target, losses) = response(OAI, ANT, &payload);
    spec::validate_anthropic_response(&target);
    let content = spec::array(spec::field(&target, "content"), "content");
    let thinking = content
        .iter()
        .find(|block| block.get("type").and_then(Value::as_str) == Some("thinking"))
        .expect("reasoning_content must map to an Anthropic thinking block");
    assert_eq!(
        spec::string(spec::field(thinking, "thinking"), ""),
        "thinking"
    );
    assert_eq!(spec::string(spec::field(thinking, "signature"), ""), "");
    assert_loss_mentioning(&losses, "signature");
}

// ---------------------------------------------------------------------------
// Anthropic response -> OpenAI response
// ---------------------------------------------------------------------------

#[test]
fn a2o_response_basic_stop_and_usage() {
    let payload = json!({
        "id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5",
        "content":[
            {"type":"thinking","thinking":"reason","signature":"sig"},
            {"type":"text","text":"Hello","citations":null},
            {"type":"tool_use","id":"toolu_1","name":"f","input":{"a":1}}
        ],
        "stop_reason":"tool_use",
        "stop_sequence":null,
        "usage":{
            "input_tokens":10,
            "output_tokens":5,
            "cache_creation_input_tokens":3,
            "cache_read_input_tokens":2,
            "output_tokens_details":{"thinking_tokens":4},
            "service_tier":"standard"
        }
    });
    let (target, losses) = response(ANT, OAI, &payload);
    spec::validate_openai_response(&target);
    assert_eq!(spec::field(&target, "object"), "chat.completion");
    assert_eq!(spec::field(&target, "service_tier"), "default");
    let choice = &spec::array(spec::field(&target, "choices"), "")[0];
    assert_eq!(choice["finish_reason"], "tool_calls");
    let message = spec::field(choice, "message");
    assert_eq!(spec::field(message, "content"), "Hello");
    assert_eq!(spec::field(message, "reasoning_content"), "reason");
    let call = &spec::array(spec::field(message, "tool_calls"), "")[0];
    assert_eq!(call["id"], "toolu_1");
    assert_eq!(call["function"]["name"], "f");
    assert_eq!(call["function"]["arguments"], "{\"a\":1}");
    let usage = spec::field(&target, "usage");
    assert_eq!(usage["prompt_tokens"], 15);
    assert_eq!(usage["completion_tokens"], 5);
    assert_eq!(usage["total_tokens"], 20);
    assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], 2);
    assert_eq!(usage["prompt_tokens_details"]["cache_write_tokens"], 3);
    assert_eq!(usage["completion_tokens_details"]["reasoning_tokens"], 4);
    assert_loss(&losses, "/content/0/signature", LossKind::Dropped);
    assert_loss(&losses, "/created", LossKind::Synthesized);
}

#[test]
fn a2o_response_stop_reasons() {
    let cases = [
        ("end_turn", "stop", 0usize),
        ("max_tokens", "length", 0),
        ("stop_sequence", "stop", 1),
        ("tool_use", "tool_calls", 0),
        ("pause_turn", "stop", 1),
        ("refusal", "content_filter", 1),
        ("model_context_window_exceeded", "length", 1),
    ];
    for (reason, expected, minimum_losses) in cases {
        let content = if reason == "tool_use" {
            json!([{"type": "tool_use", "id": "toolu_1", "name": "f", "input": {}}])
        } else {
            json!([{"type": "text", "text": "t"}])
        };
        let payload = json!({
            "id":"msg","type":"message","role":"assistant","model":"m",
            "content":content,
            "stop_reason":reason,
            "stop_sequence":null,
            "usage":{"input_tokens":1,"output_tokens":1}
        });
        let (target, losses) = response(ANT, OAI, &payload);
        spec::validate_openai_response(&target);
        let choice = &spec::array(spec::field(&target, "choices"), "")[0];
        assert_eq!(choice["finish_reason"], expected, "stop_reason {reason}");
        assert!(
            losses.len() >= minimum_losses,
            "stop_reason {reason} produced too few losses: {losses:?}"
        );
    }

    let payload = json!({
        "id":"msg","type":"message","role":"assistant","model":"m",
        "content":[{"type":"text","text":"t"}],
        "stop_reason":"stop_sequence",
        "stop_sequence":"END",
        "usage":{"input_tokens":1,"output_tokens":1}
    });
    let (target, losses) = response(ANT, OAI, &payload);
    spec::validate_openai_response(&target);
    assert_loss(&losses, "/stop_sequence", LossKind::Dropped);
    assert_loss_mentioning(&losses, "stop_sequence");
}

#[test]
fn a2o_response_content_block_losses() {
    let payload = json!({
        "id":"msg","type":"message","role":"assistant","model":"m",
        "content":[
            {"type":"text","text":"cited","citations":[{"type":"char_location","cited_text":"c","document_index":0,"document_title":null,"start_char_index":0,"end_char_index":1}]},
            {"type":"redacted_thinking","data":"opaque"},
            {"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"q"}},
            {"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[]}
        ],
        "stop_reason":"end_turn",
        "stop_sequence":null,
        "usage":{"input_tokens":1,"output_tokens":1}
    });
    let (target, losses) = response(ANT, OAI, &payload);
    spec::validate_openai_response(&target);
    let message = spec::field(
        &spec::array(spec::field(&target, "choices"), "")[0],
        "message",
    );
    assert_eq!(spec::field(message, "content"), "cited");
    assert_loss_mentioning(&losses, "citation");
    assert_loss_mentioning(&losses, "redacted thinking");
    assert_loss_mentioning(&losses, "server_tool_use");
    assert_loss_mentioning(&losses, "web_search_tool_result");
}

#[test]
fn a2o_response_usage_and_tier() {
    let payload = json!({
        "id":"msg","type":"message","role":"assistant","model":"m",
        "content":[{"type":"text","text":"t"}],
        "stop_reason":"end_turn","stop_sequence":null,
        "usage":{
            "input_tokens":10,"output_tokens":5,
            "cache_creation":{"ephemeral_5m_input_tokens":2,"ephemeral_1h_input_tokens":3},
            "cache_read_input_tokens":4,
            "output_tokens_details":{"thinking_tokens":1},
            "server_tool_use":{"web_search_requests":2,"web_fetch_requests":1},
            "service_tier":"priority",
            "inference_geo":"us",
            "speed":"fast"
        }
    });
    let (target, losses) = response(ANT, OAI, &payload);
    spec::validate_openai_response(&target);
    let usage = spec::field(&target, "usage");
    assert_eq!(usage["prompt_tokens"], 19);
    assert_eq!(usage["prompt_tokens_details"]["cache_write_tokens"], 5);
    assert_eq!(spec::field(&target, "service_tier"), "priority");
    assert_loss_mentioning(&losses, "cache-write TTL breakdown");
    assert_loss_mentioning(&losses, "server-tool");
    assert_loss(&losses, "/usage/inference_geo", LossKind::Dropped);
    assert_loss(&losses, "/usage/service_tier", LossKind::Approximated);
}

#[test]
fn a2o_response_unknown_and_identity_fields() {
    let payload = json!({
        "id":"msg","type":"message","role":"assistant","model":"m",
        "content":[{"type":"text","text":"t"}],
        "stop_reason":"end_turn","stop_sequence":null,
        "usage":{"input_tokens":1,"output_tokens":1},
        "container":{"id":"c"},
        "stop_details":{"type":"refusal","category":"cyber","explanation":null},
        "diagnostics":{"cache_miss_reason":null},
        "future_field":{"x":1}
    });
    let (target, losses) = response(ANT, OAI, &payload);
    spec::validate_openai_response(&target);
    assert_loss(&losses, "/container", LossKind::Dropped);
    assert_loss(&losses, "/stop_details", LossKind::Dropped);
    assert_loss(&losses, "/diagnostics", LossKind::Dropped);
    assert_loss(&losses, "/future_field", LossKind::Dropped);
}

// ---------------------------------------------------------------------------
// Error bodies
// ---------------------------------------------------------------------------

#[test]
fn o2a_error_body() {
    let payload = json!({
        "error":{"type":"invalid_request_error","message":"bad request","param":"model","code":"invalid_model"}
    });
    let output = convert(Direction::Input, OAI, ANT, &body(&payload)).unwrap();
    let target: Value = json_body(&output);
    assert_eq!(target["type"], "error");
    assert_eq!(target["error"]["type"], "invalid_request_error");
    assert_eq!(target["error"]["message"], "bad request");
    assert_loss(&output.losses, "/error/param", LossKind::Dropped);
    assert_loss(&output.losses, "/error/code", LossKind::Dropped);

    let mappings = [
        ("insufficient_quota", "billing_error"),
        ("server_error", "api_error"),
        ("overloaded_error", "overloaded_error"),
    ];
    for (source, expected) in mappings {
        let payload = json!({"error":{"type":source,"message":"m","param":null,"code":null}});
        let output = convert(Direction::Input, OAI, ANT, &body(&payload)).unwrap();
        let target: Value = json_body(&output);
        assert_eq!(target["error"]["type"], expected, "error type {source}");
    }
}

#[test]
fn a2o_error_body() {
    let payload = json!({
        "type":"error",
        "error":{"type":"not_found_error","message":"not found"},
        "request_id":"req_1"
    });
    let output = convert(Direction::Input, ANT, OAI, &body(&payload)).unwrap();
    let target: Value = json_body(&output);
    assert_eq!(target["error"]["type"], "not_found_error");
    assert_eq!(target["error"]["message"], "not found");
    assert!(target["error"].get("param").is_some_and(Value::is_null));
    assert!(target["error"].get("code").is_some_and(Value::is_null));
    assert_loss(&output.losses, "/request_id", LossKind::Dropped);

    let mappings = [
        ("billing_error", "insufficient_quota"),
        ("timeout_error", "api_error"),
        ("conflict_error", "invalid_request_error"),
        ("request_too_large", "invalid_request_error"),
    ];
    for (source, expected) in mappings {
        let payload =
            json!({"type":"error","error":{"type":source,"message":"m"},"request_id":"r"});
        let output = convert(Direction::Input, ANT, OAI, &body(&payload)).unwrap();
        let target: Value = json_body(&output);
        assert_eq!(target["error"]["type"], expected, "error type {source}");
    }
}

// ---------------------------------------------------------------------------
// Streaming: OpenAI -> Anthropic
// ---------------------------------------------------------------------------

fn o2a_basic_stream() -> &'static str {
    concat!(
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"gpt-5\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2,\"total_tokens\":12}}\n\n",
        "data: [DONE]\n\n"
    )
}

#[test]
fn o2a_stream_basic_sequence() {
    let (body, losses) = stream(OAI, ANT, o2a_basic_stream(), &ConversionOptions::default());
    let frames = spec::validate_anthropic_stream(&body);
    let mut text = String::new();
    for (event, data) in &frames {
        if event.as_deref() == Some("content_block_delta") {
            let delta = spec::field(data, "delta");
            if delta["type"] == "text_delta" {
                text.push_str(delta["text"].as_str().unwrap());
            }
        }
    }
    assert_eq!(text, "Hello");
    let delta = frames
        .iter()
        .find(|(event, _)| event.as_deref() == Some("message_delta"))
        .map(|(_, data)| data)
        .unwrap();
    assert_eq!(delta["delta"]["stop_reason"], "end_turn");
    assert_eq!(delta["usage"]["input_tokens"], 10);
    assert_eq!(delta["usage"]["output_tokens"], 2);
    assert_loss(&losses, "/created", LossKind::Dropped);
}

#[test]
fn o2a_stream_is_invariant_under_chunk_splits() {
    let expected = stream(OAI, ANT, o2a_basic_stream(), &ConversionOptions::default()).0;
    let mut converter =
        StreamConverter::new(Direction::Output, OAI, ANT, ConversionOptions::default()).unwrap();
    let mut actual = String::new();
    for byte in o2a_basic_stream().as_bytes() {
        actual.push_str(&converter.push(&[*byte]).unwrap());
    }
    actual.push_str(&converter.finish().unwrap());
    assert_eq!(actual, expected);
}

#[test]
fn o2a_stream_tool_calls_are_valid() {
    let body = concat!(
        "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"tool_calls\":[{\"index\":0,\"id\":\"call_abc\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"loc\\\"\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\":\\\"SF\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, _) = stream(OAI, ANT, body, &ConversionOptions::default());
    let frames = spec::validate_anthropic_stream(&converted);
    let inputs = spec::anthropic_tool_inputs(&frames);
    assert_eq!(inputs.len(), 1);
    let parsed: Value = serde_json::from_str(&inputs[0].1).expect("tool input JSON");
    assert!(parsed.is_object());
    assert_eq!(parsed["loc"], "SF");
    let stop = frames
        .iter()
        .find(|(event, _)| event.as_deref() == Some("message_delta"))
        .map(|(_, data)| data["delta"]["stop_reason"].as_str().unwrap().to_owned())
        .unwrap();
    assert_eq!(stop, "tool_use");
}

#[test]
fn o2a_stream_invalid_tool_arguments_must_stay_parseable() {
    let body = concat!(
        "data: {\"id\":\"c3\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"{not json\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c3\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, losses) = stream(OAI, ANT, body, &ConversionOptions::default());
    let frames = spec::validate_anthropic_stream(&converted);
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Invalid),
        "invalid source arguments must be reported"
    );
    let inputs = spec::anthropic_tool_inputs(&frames);
    assert_eq!(inputs.len(), 1);
    let parsed: Result<Value, _> = serde_json::from_str(&inputs[0].1);
    assert!(
        parsed.as_ref().is_ok_and(Value::is_object),
        "Anthropic content_block_delta input_json_delta must accumulate to a JSON object, got {:?}",
        inputs[0].1
    );
}

#[test]
fn o2a_stream_reasoning() {
    let body = concat!(
        "data: {\"id\":\"c4\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c4\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c4\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, losses) = stream(OAI, ANT, body, &ConversionOptions::default());
    spec::validate_anthropic_stream(&converted);
    assert!(converted.contains("\"thinking_delta\""));
    assert!(converted.contains("\"signature_delta\""));
    assert_loss_mentioning(&losses, "signature");

    let options = ConversionOptions {
        thinking: ThinkingField::Drop,
        ..ConversionOptions::default()
    };
    let (converted, losses) = stream(OAI, ANT, body, &options);
    spec::validate_anthropic_stream(&converted);
    assert!(!converted.contains("thinking_delta"));
    assert_loss_mentioning(&losses, "reasoning");
}

#[test]
fn o2a_stream_error_frame() {
    let body = concat!(
        "data: {\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, _) = stream(OAI, ANT, body, &ConversionOptions::default());
    let frames = spec::parse_sse(&converted);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].event.as_deref(), Some("error"));
    let data: Value = serde_json::from_str(&frames[0].data).unwrap();
    assert_eq!(data["type"], "error");
    assert_eq!(data["error"]["type"], "overloaded_error");
    assert_eq!(data["error"]["message"], "Overloaded");
}

// ---------------------------------------------------------------------------
// Streaming: Anthropic -> OpenAI
// ---------------------------------------------------------------------------

fn a2o_basic_stream() -> &'static str {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-opus-5\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":1,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0,\"service_tier\":\"standard\"}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
}

#[test]
fn a2o_stream_basic_sequence_and_usage_omitted() {
    let (converted, losses) = stream(ANT, OAI, a2o_basic_stream(), &ConversionOptions::default());
    let frames = spec::validate_openai_stream(&converted);
    let mut text = String::new();
    let mut finish = None;
    for (_, chunk) in &frames {
        let Some(chunk) = chunk else { continue };
        for choice in chunk["choices"].as_array().into_iter().flatten() {
            if let Some(content) = choice["delta"]["content"].as_str() {
                text.push_str(content);
            }
            if !choice["finish_reason"].is_null() {
                finish = Some(choice["finish_reason"].as_str().unwrap().to_owned());
            }
        }
    }
    assert_eq!(text, "Hello");
    assert_eq!(finish.as_deref(), Some("stop"));
    for (_, chunk) in &frames {
        if let Some(chunk) = chunk {
            assert!(
                chunk.get("usage").is_none(),
                "StreamUsage::Omit must not emit usage fields"
            );
        }
    }
    assert_loss(&losses, "/created", LossKind::Synthesized);
}

#[test]
fn a2o_stream_usage_include() {
    let options = ConversionOptions {
        stream_usage: StreamUsage::Include,
        ..ConversionOptions::default()
    };
    let (converted, _) = stream(ANT, OAI, a2o_basic_stream(), &options);
    let frames = spec::validate_openai_stream(&converted);
    let chunks: Vec<&Value> = frames
        .iter()
        .filter_map(|(_, chunk)| chunk.as_ref())
        .collect();
    assert!(chunks.len() >= 3);
    let last = chunks.last().unwrap();
    assert!(last["choices"].as_array().unwrap().is_empty());
    assert_eq!(last["usage"]["prompt_tokens"], 10);
    assert_eq!(last["usage"]["completion_tokens"], 2);
    assert_eq!(last["usage"]["total_tokens"], 12);
    for chunk in &chunks[..chunks.len() - 1] {
        assert!(
            chunk.get("usage").is_some_and(Value::is_null),
            "regular chunks must carry usage:null when include_usage is requested"
        );
    }
}

#[test]
fn a2o_stream_tool_use() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\":\\\"SF\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let (converted, _) = stream(ANT, OAI, body, &ConversionOptions::default());
    let frames = spec::validate_openai_stream(&converted);
    let inputs = spec::openai_tool_inputs(&frames);
    assert_eq!(inputs.len(), 1);
    let parsed: Value = serde_json::from_str(&inputs[0].1).expect("streamed arguments JSON");
    assert_eq!(parsed["city"], "SF");
    let finish = frames
        .iter()
        .filter_map(|(_, chunk)| chunk.as_ref())
        .flat_map(|chunk| chunk["choices"].as_array().into_iter().flatten())
        .find_map(|choice| choice["finish_reason"].as_str())
        .unwrap();
    assert_eq!(finish, "tool_calls");
}

#[test]
fn a2o_stream_thinking() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_3\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"reason\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let (converted, losses) = stream(ANT, OAI, body, &ConversionOptions::default());
    let frames = spec::validate_openai_stream(&converted);
    let mut reasoning = String::new();
    for (_, chunk) in &frames {
        if let Some(chunk) = chunk {
            for choice in chunk["choices"].as_array().into_iter().flatten() {
                if let Some(text) = choice["delta"]["reasoning_content"].as_str() {
                    reasoning.push_str(text);
                }
            }
        }
    }
    assert_eq!(reasoning, "reason");
    assert_loss_mentioning(&losses, "signature");
}

#[test]
fn a2o_stream_ping_unknown_and_merged_text_blocks() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_4\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: ping\n",
        "data: {\"type\":\"ping\"}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"one\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"two\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: mystery_event\n",
        "data: {\"type\":\"mystery_event\",\"x\":1}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let (converted, losses) = stream(ANT, OAI, body, &ConversionOptions::default());
    spec::validate_openai_stream(&converted);
    assert_loss_mentioning(&losses, "text blocks were merged");
    assert_loss_mentioning(&losses, "unknown Anthropic stream event");
}

#[test]
fn a2o_stream_error_event() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_5\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: error\n",
        "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n"
    );
    let (converted, _) = stream(ANT, OAI, body, &ConversionOptions::default());
    let frames = spec::parse_sse(&converted);
    let last = frames.last().unwrap();
    assert!(last.event.is_none());
    assert!(last.data != "[DONE]");
    let data: Value = serde_json::from_str(&last.data).unwrap();
    assert_eq!(data["error"]["type"], "overloaded_error");
    assert_eq!(data["error"]["message"], "Overloaded");
}

// ---------------------------------------------------------------------------
// Loss model, strict mode, identity, unicode
// ---------------------------------------------------------------------------

#[test]
fn losses_are_deduplicated_and_well_formed() {
    let payload = json!({
        "model":"gpt-5","max_tokens":64,
        "messages":[
            {"role":"user","content":"a","custom":1},
            {"role":"user","content":"b","custom":2}
        ]
    });
    let (_, losses) = request(OAI, ANT, &payload);
    assert!(!losses.is_empty());
    let mut seen = std::collections::HashSet::new();
    for loss in &losses {
        assert!(
            loss.path.starts_with('/'),
            "loss path must be a JSON pointer: {loss:?}"
        );
        assert!(
            !loss.description.is_empty(),
            "loss description must not be empty"
        );
        assert!(
            seen.insert((loss.path.clone(), loss.kind, loss.description.clone())),
            "duplicate loss: {loss:?}"
        );
    }
}

#[test]
fn strict_mode_rejects_lossy_and_accepts_lossless() {
    let lossy = json!({"model":"gpt-5","messages":[{"role":"user","content":"x"}]});
    let options = ConversionOptions {
        strict: true,
        ..ConversionOptions::default()
    };
    let error =
        convert_with_options(Direction::Input, OAI, ANT, &body(&lossy), &options).unwrap_err();
    match error {
        Error::Lossy { losses } => assert!(!losses.is_empty()),
        other => panic!("expected Lossy, got {other:?}"),
    }

    let lossless = json!({
        "model":"gpt-5","max_tokens":64,
        "messages":[{"role":"user","content":"x"}]
    });
    let output = convert_with_options(Direction::Input, OAI, ANT, &body(&lossless), &options)
        .expect("representable request must convert in strict mode");
    assert!(output.losses.is_empty());
}

#[test]
fn identity_conversion_is_byte_verbatim() {
    let body = "  {\n  \"model\" : \"gpt-5\", \"messages\": [ ]  }\n";
    let output = convert(Direction::Input, OAI, OAI, body).unwrap();
    assert_eq!(output.body, body);
    assert!(output.losses.is_empty());
    assert!(!output.is_stream);

    let sse = "event: ping\ndata: {\"type\":\"ping\"}\n\n";
    let output = convert(Direction::Output, ANT, ANT, sse).unwrap();
    assert_eq!(output.body, sse);
    assert!(output.is_stream);
}

#[test]
fn unicode_round_trip() {
    let text = "héllo 世界 🦀 \u{2028}line";
    let (target, _) = request(
        OAI,
        ANT,
        &json!({
            "model":"gpt-5","max_tokens":16,
            "messages":[{"role":"user","content":text}]
        }),
    );
    spec::validate_anthropic_request(&target);
    assert_eq!(
        text_of(spec::field(message_at(&target, 0), "content")),
        text
    );

    let (target, _) = request(
        ANT,
        OAI,
        &json!({
            "model":"claude-opus-5","max_tokens":16,
            "messages":[{"role":"user","content":text}]
        }),
    );
    spec::validate_openai_request(&target);
    assert_eq!(
        text_of(spec::field(message_at(&target, 0), "content")),
        text
    );
}

#[test]
fn timestamp_policy_controls_synthesized_created() {
    let payload = json!({
        "id":"msg","type":"message","role":"assistant","model":"m",
        "content":[{"type":"text","text":"t"}],
        "stop_reason":"end_turn","stop_sequence":null,
        "usage":{"input_tokens":1,"output_tokens":1}
    });
    let options = ConversionOptions {
        timestamp: TimestampPolicy::Fixed(1234),
        ..ConversionOptions::default()
    };
    let (target, _) = convert_output_with(ANT, OAI, &payload, &options);
    assert_eq!(spec::field(&target, "created"), 1234);
}

// ---------------------------------------------------------------------------
// Additional loss-completeness and target-validity cases
// ---------------------------------------------------------------------------

#[test]
fn a2o_request_thinking_budget_is_reported_even_with_effort() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":4096,
        "messages":[{"role":"user","content":"x"}],
        "thinking":{"type":"enabled","budget_tokens":2048},
        "output_config":{"effort":"high"}
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    assert_eq!(spec::field(&target, "reasoning_effort"), "high");
    assert_loss(&losses, "/thinking/budget_tokens", LossKind::Dropped);
}

#[test]
fn a2o_stream_tool_input_loss_uses_the_source_json_pointer() {
    let body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_x\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":null}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let (converted, losses) = stream(ANT, OAI, body, &ConversionOptions::default());
    assert!(converted.contains("tool_calls"));
    assert_loss(&losses, "/content_block/input", LossKind::Invalid);
}

#[test]
fn o2a_stream_scalar_tool_arguments_must_stay_parseable() {
    let body = concat!(
        "data: {\"id\":\"c5\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"42\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c5\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, losses) = stream(OAI, ANT, body, &ConversionOptions::default());
    let frames = spec::validate_anthropic_stream(&converted);
    assert!(
        losses.iter().any(|loss| loss.kind == LossKind::Invalid),
        "non-object source arguments must be reported"
    );
    let inputs = spec::anthropic_tool_inputs(&frames);
    assert_eq!(inputs.len(), 1);
    let parsed: Result<Value, _> = serde_json::from_str(&inputs[0].1);
    assert!(
        parsed.as_ref().is_ok_and(Value::is_object),
        "Anthropic tool_use.input must be an object, got {:?}",
        inputs[0].1
    );
}

#[test]
fn o2a_stream_custom_tool_call_is_wrapped_for_anthropic() {
    // The official `ChatCompletionMessageToolCallChunk` only defines
    // `type: "function"`, but the non-stream conversion represents a custom
    // call as a tool_use with the raw input wrapped in an object. Streaming
    // uses the same approximation.
    let body = concat!(
        "data: {\"id\":\"c6\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_c\",\"type\":\"custom\",\"custom\":{\"name\":\"code\",\"input\":\"print(1)\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c6\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (converted, losses) = stream(OAI, ANT, body, &ConversionOptions::default());
    let frames = spec::validate_anthropic_stream(&converted);
    let has_tool = frames.iter().any(|(event, data)| {
        event.as_deref() == Some("content_block_start")
            && data["content_block"]["type"] == "tool_use"
    });
    assert!(has_tool);
    let inputs = spec::anthropic_tool_inputs(&frames);
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].1, "{\"input\":\"print(1)\"}");
    assert_loss_mentioning(&losses, "wrapped");
}

#[test]
fn a2o_request_document_without_title_does_not_invent_metadata_silently() {
    let payload = json!({
        "model":"claude-opus-5",
        "max_tokens":10,
        "messages":[{"role":"user","content":[
            {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="}}
        ]}]
    });
    let (target, losses) = request(ANT, OAI, &payload);
    spec::validate_openai_request(&target);
    let part = &spec::array(spec::field(message_at(&target, 0), "content"), "")[0];
    let filename = part["file"].get("filename");
    if filename.is_some() {
        assert!(
            losses
                .iter()
                .any(|loss| loss.kind == LossKind::Synthesized && loss.path.contains("filename")),
            "a filename invented for the target must be reported as Synthesized; losses: {losses:#?}"
        );
    }
}
