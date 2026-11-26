mod support;

use nazgul::{
    ConversionOptions, Direction, Error, Format, StreamConverter, ThinkingField, convert,
};
use serde_json::Value;
use support::json_frames_without_done as json_frames;
use support::{convert_stream_with_options as convert_stream, include_usage_options};

fn openai_text_stream() -> &'static str {
    concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
        "data: [DONE]\n\n"
    )
}

fn anthropic_text_stream() -> &'static str {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    )
}

#[test]
fn openai_text_stream_to_anthropic() {
    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        openai_text_stream(),
        ConversionOptions::default(),
    );
    let events = json_frames(&output);
    let names: Vec<&str> = events
        .iter()
        .filter_map(|(event, _)| event.as_deref())
        .collect();
    assert_eq!(
        names,
        vec![
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ]
    );
    assert_eq!(events[0].1["message"]["id"], "c1");
    assert_eq!(events[0].1["message"]["usage"]["input_tokens"], 0);
    assert_eq!(events[2].1["delta"]["text"], "Hel");
    assert_eq!(events[3].1["delta"]["text"], "lo");
    assert_eq!(events[5].1["delta"]["stop_reason"], "end_turn");
    assert_eq!(events[5].1["usage"]["input_tokens"], 3);
    assert_eq!(events[5].1["usage"]["output_tokens"], 2);
    assert!(
        losses
            .iter()
            .all(|loss| loss.path == "/created" || loss.path == "/message/usage/input_tokens"),
        "{losses:?}"
    );
}

#[test]
fn openai_reasoning_and_tool_stream_to_anthropic() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"weather\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\\\"SF\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    );
    let events = json_frames(&output);
    let starts: Vec<&Value> = events
        .iter()
        .filter(|(event, _)| event.as_deref() == Some("content_block_start"))
        .map(|(_, value)| value)
        .collect();
    assert_eq!(starts.len(), 3);
    assert_eq!(starts[0]["content_block"]["type"], "thinking");
    assert_eq!(starts[1]["content_block"]["type"], "text");
    assert_eq!(starts[2]["content_block"]["type"], "tool_use");
    assert_eq!(starts[2]["content_block"]["id"], "call_1");
    assert_eq!(starts[2]["content_block"]["name"], "weather");
    let deltas = events
        .iter()
        .filter(|(event, _)| event.as_deref() == Some("content_block_delta"))
        .map(|(_, value)| value)
        .collect::<Vec<_>>();
    assert_eq!(deltas[0]["delta"]["thinking"], "think");
    assert_eq!(deltas[1]["delta"]["type"], "signature_delta");
    assert_eq!(deltas[2]["delta"]["text"], "answer");
    assert_eq!(deltas[3]["delta"]["partial_json"], "{\"city\":\"SF\"}");
    let message_delta = events
        .iter()
        .find(|(event, _)| event.as_deref() == Some("message_delta"))
        .unwrap();
    assert_eq!(message_delta.1["delta"]["stop_reason"], "tool_use");
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.contains("signature")
                && loss.kind == nazgul::LossKind::Synthesized)
    );
}

#[test]
fn anthropic_text_stream_to_openai() {
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic_text_stream(),
        include_usage_options(),
    );
    assert!(output.ends_with("data: [DONE]\n\n"));
    let chunks = json_frames(&output);
    assert_eq!(chunks[0].1["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(chunks[1].1["choices"][0]["delta"]["content"], "Hel");
    assert_eq!(chunks[2].1["choices"][0]["delta"]["content"], "lo");
    let finish = chunks
        .iter()
        .find(|(_, value)| value["choices"][0]["finish_reason"] == "stop")
        .unwrap();
    assert_eq!(finish.1["choices"][0]["finish_reason"], "stop");
    let usage = chunks
        .iter()
        .find(|(_, value)| value["choices"].as_array().is_some_and(Vec::is_empty))
        .unwrap();
    assert_eq!(usage.1["usage"]["prompt_tokens"], 3);
    assert_eq!(usage.1["usage"]["completion_tokens"], 2);
    assert!(
        losses
            .iter()
            .any(|loss| loss.path == "/created" && loss.kind == nazgul::LossKind::Synthesized)
    );
}

#[test]
fn anthropic_thinking_and_tool_stream_to_openai() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0,\"service_tier\":\"standard\"}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"think\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"weather\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"SF\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    let chunks = json_frames(&output);
    let reasoning = chunks
        .iter()
        .find(|(_, value)| {
            value["choices"][0]["delta"]
                .get("reasoning_content")
                .is_some()
        })
        .unwrap();
    assert_eq!(
        reasoning.1["choices"][0]["delta"]["reasoning_content"],
        "think"
    );
    let tool = chunks
        .iter()
        .find(|(_, value)| value["choices"][0]["delta"].get("tool_calls").is_some())
        .unwrap();
    assert_eq!(
        tool.1["choices"][0]["delta"]["tool_calls"][0]["id"],
        "call_1"
    );
    let finish = chunks
        .iter()
        .find(|(_, value)| value["choices"][0]["finish_reason"] == "tool_calls")
        .unwrap();
    assert_eq!(finish.1["choices"][0]["finish_reason"], "tool_calls");
    assert!(losses.iter().any(|loss| loss.path == "/delta/signature"));
}

#[test]
fn stream_conversion_is_invariant_under_chunk_splits() {
    for (from, to, input) in [
        (
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            openai_text_stream(),
        ),
        (
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            anthropic_text_stream(),
        ),
    ] {
        let options = ConversionOptions::default();
        let baseline = convert_stream(from, to, input, options.clone()).0;
        for split in 0..=input.len() {
            let mut converter =
                StreamConverter::new(Direction::Output, from, to, options.clone()).unwrap();
            let mut output = converter.push(&input.as_bytes()[..split]).unwrap();
            output.push_str(&converter.push(&input.as_bytes()[split..]).unwrap());
            output.push_str(&converter.finish().unwrap());
            assert_eq!(output, baseline, "split at {split}");
        }
    }
}

#[test]
fn whole_body_stream_conversion_matches_incremental() {
    for (from, to, input) in [
        (
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            openai_text_stream(),
        ),
        (
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            anthropic_text_stream(),
        ),
    ] {
        let incremental = convert_stream(from, to, input, ConversionOptions::default()).0;
        let whole = convert(Direction::Output, from, to, input).unwrap();
        assert!(whole.is_stream);
        assert_eq!(whole.body, incremental);
    }
}

#[test]
fn strict_stream_rejects_losses() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        ConversionOptions {
            strict: true,
            ..ConversionOptions::default()
        },
    )
    .unwrap();
    let error = converter.push(input.as_bytes()).unwrap_err();
    assert!(matches!(error, Error::Lossy { .. }));
}

#[test]
fn error_events_are_converted() {
    let (output, _) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        "data: {\"error\":{\"message\":\"boom\",\"type\":\"rate_limit_error\"}}\n\n",
        ConversionOptions::default(),
    );
    let events = json_frames(&output);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0.as_deref(), Some("error"));
    assert_eq!(events[0].1["type"], "error");
    assert_eq!(events[0].1["error"]["type"], "rate_limit_error");

    let (output, _) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n",
        ConversionOptions::default(),
    );
    let chunks = json_frames(&output);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].1["error"]["type"], "overloaded_error");
    assert!(!output.contains("[DONE]"));
}

#[test]
fn pings_are_ignored() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: ping\ndata: {\"type\":\"ping\"}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    assert!(!output.contains("ping"));
    assert!(output.ends_with("data: [DONE]\n\n"));
    assert!(!losses.iter().any(|loss| loss.path.contains("ping")));
}

#[test]
fn truncated_streams_are_terminated_with_errors() {
    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        ConversionOptions::default(),
    );
    assert!(output.contains("event: error"));
    assert!(output.contains("upstream stream ended before a finish reason"));
    assert!(!output.contains("event: message_stop"));
    assert!(losses
        .iter()
        .any(|loss| loss.path == "/finish_reason" && loss.kind == nazgul::LossKind::Synthesized));

    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n"
        ),
        ConversionOptions::default(),
    );
    assert!(output.contains("stream_truncated"));
    assert!(!output.contains("\"finish_reason\":\"stop\""));
    assert!(!output.contains("[DONE]"));
    assert!(losses.iter().any(|loss| loss.path == "/message_stop"));
}

#[test]
fn thinking_field_affects_streams() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"think\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions {
            thinking: ThinkingField::Drop,
            ..ConversionOptions::default()
        },
    );
    assert!(!output.contains("reasoning_content"));
    assert!(losses.iter().any(|loss| loss.path.contains("thinking")));
}

#[test]
fn openai_stream_multiple_choices_reports_loss() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"zero\"},\"finish_reason\":null},{\"index\":1,\"delta\":{\"content\":\"one\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    );
    assert!(output.contains("\"text\":\"zero\""));
    assert!(!output.contains("\"text\":\"one\""));
    assert!(losses.iter().any(|loss| loss.path == "/choices/1"));
}

#[test]
fn openai_reasoning_aliases_are_accepted() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    );
    assert!(output.contains("\"thinking\":\"think\""));

    let (output, _) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic_text_stream(),
        ConversionOptions {
            thinking: ThinkingField::Reasoning,
            ..ConversionOptions::default()
        },
    );
    assert!(output.contains("\"content\":\"Hel\""));
}

#[test]
fn openai_stream_custom_reasoning_field_is_supported() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_details\":\"think\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions {
            thinking: ThinkingField::Custom("reasoning_details".into()),
            ..ConversionOptions::default()
        },
    );
    assert!(output.contains("\"thinking\":\"think\""));
    assert!(
        !losses
            .iter()
            .any(|loss| loss.path.contains("reasoning_details"))
    );

    let (output, losses) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions {
            thinking: ThinkingField::Drop,
            ..ConversionOptions::default()
        },
    );
    assert!(!output.contains("thinking"));
    assert!(
        losses
            .iter()
            .any(|loss| loss.path.contains("reasoning_details"))
    );
}

#[test]
fn openai_interleaved_tool_calls_are_preserved() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_0\",\"type\":\"function\",\"function\":{\"name\":\"a\",\"arguments\":\"{\\\"a\\\":\"}},{\"index\":1,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"b\",\"arguments\":\"{\\\"b\\\":\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\"2}\"}},{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    );
    let events = json_frames(&output);
    let starts = events
        .iter()
        .filter(|(event, value)| {
            event.as_deref() == Some("content_block_start")
                && value["content_block"]["type"] == "tool_use"
        })
        .map(|(_, value)| value)
        .collect::<Vec<_>>();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["content_block"]["name"], "a");
    assert_eq!(starts[1]["content_block"]["name"], "b");
    let deltas = events
        .iter()
        .filter(|(event, value)| {
            event.as_deref() == Some("content_block_delta")
                && value["delta"]["type"] == "input_json_delta"
        })
        .map(|(_, value)| value["delta"]["partial_json"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(deltas, vec!["{\"a\":1}", "{\"b\":2}"]);
}

#[test]
fn openai_usage_only_chunk_is_used() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    );
    let events = json_frames(&output);
    let message_delta = events
        .iter()
        .find(|(event, _)| event.as_deref() == Some("message_delta"))
        .unwrap();
    assert_eq!(message_delta.1["usage"]["input_tokens"], 7);
    assert_eq!(message_delta.1["usage"]["output_tokens"], 3);
}

#[test]
fn anthropic_citations_and_server_blocks_report_losses() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"citations_delta\",\"citations\":[{\"type\":\"page_location\",\"cited_text\":\"x\"}]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srv_1\",\"content\":[]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    assert!(output.contains("\"content\":\"hi\""));
    assert!(losses.iter().any(|loss| loss.path == "/delta/citations"));
    assert!(losses.iter().any(|loss| loss.path == "/content_block"));
}

#[test]
fn anthropic_multiple_message_deltas_use_last_values() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":null,\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        include_usage_options(),
    );
    let chunks = json_frames(&output);
    let finish = chunks
        .iter()
        .find(|(_, value)| value["choices"][0]["finish_reason"] == "length")
        .unwrap();
    assert_eq!(finish.1["choices"][0]["finish_reason"], "length");
    let usage = chunks
        .iter()
        .find(|(_, value)| value["choices"].as_array().is_some_and(Vec::is_empty))
        .unwrap();
    assert_eq!(usage.1["usage"]["completion_tokens"], 5);
}

#[test]
fn anthropic_unknown_events_are_ignored_with_loss() {
    let input = concat!(
        "event: future_event\ndata: {\"type\":\"future_event\",\"x\":1}\n\n",
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    assert!(output.ends_with("data: [DONE]\n\n"));
    assert!(losses.iter().any(|loss| loss.path.contains("future_event")));
}

#[test]
fn anthropic_error_after_content_stops_the_stream() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n"
    );
    let (output, _) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    assert!(output.contains("\"content\":\"hi\""));
    let error_frame = json_frames(&output)
        .into_iter()
        .find(|(_, value)| value.get("error").is_some())
        .expect("error frame");
    assert_eq!(error_frame.1["error"]["message"], "busy");
    assert_eq!(error_frame.1["error"]["type"], "overloaded_error");
    assert!(!output.contains("[DONE]"));
}

#[test]
fn multibyte_utf8_splits_are_safe() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"你好🙂\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let expected = convert_stream(
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        input,
        ConversionOptions::default(),
    )
    .0;
    for split in 0..=input.len() {
        let mut converter = StreamConverter::new(
            Direction::Output,
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            ConversionOptions::default(),
        )
        .unwrap();
        let mut output = converter.push(&input.as_bytes()[..split]).unwrap();
        output.push_str(&converter.push(&input.as_bytes()[split..]).unwrap());
        output.push_str(&converter.finish().unwrap());
        assert_eq!(output, expected, "split at {split}");
    }
    assert!(expected.contains("你好🙂"));
}

#[test]
fn anthropic_empty_tool_input_gets_empty_object_arguments() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"noop\",\"input\":{}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    let chunks = json_frames(&output);
    let arguments = chunks
        .iter()
        .filter_map(|(_, value)| {
            value["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"].as_str()
        })
        .collect::<String>();
    assert_eq!(arguments, "{}");
}

#[test]
fn anthropic_prefilled_tool_input_ignores_later_deltas() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"f\",\"input\":{\"x\":1}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\":\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        input,
        ConversionOptions::default(),
    );
    let chunks = json_frames(&output);
    let arguments = chunks
        .iter()
        .filter_map(|(_, value)| {
            value["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"].as_str()
        })
        .collect::<String>();
    assert_eq!(arguments, "{\"x\":1}");
    assert!(losses.iter().any(|loss| loss.path == "/delta/partial_json"));
}

#[test]
fn finish_is_idempotent() {
    let input = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
    );
    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        ConversionOptions::default(),
    )
    .unwrap();
    converter.push(input.as_bytes()).unwrap();
    assert!(!converter.finish().unwrap().is_empty());
    assert!(converter.finish().unwrap().is_empty());
    assert!(converter.push(b"data: [DONE]\n\n").is_err());
}
