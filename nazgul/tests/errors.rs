use nazgul::{ConversionOptions, Direction, Error, Format, StreamConverter, convert};

fn input_error(from: Format, to: Format, body: &str) -> Error {
    convert(Direction::Input, from, to, body).unwrap_err()
}

fn output_error(from: Format, to: Format, body: &str) -> Error {
    convert(Direction::Output, from, to, body).unwrap_err()
}

#[test]
fn empty_and_invalid_json_bodies_are_rejected() {
    for direction in [Direction::Input, Direction::Output] {
        assert!(matches!(
            convert(
                direction,
                Format::OpenAiChatCompletions,
                Format::AnthropicMessages,
                "   "
            )
            .unwrap_err(),
            Error::InvalidBody { .. }
        ));
    }
    assert!(matches!(
        input_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            "{not json"
        ),
        Error::Json { .. }
    ));
    assert!(matches!(
        input_error(
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            "[]"
        ),
        Error::InvalidBody { .. }
    ));
}

#[test]
fn missing_required_fields_are_rejected() {
    assert!(matches!(
        input_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            r#"{"messages": [{"role": "user", "content": "hi"}]}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        input_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            r#"{"model": "m", "messages": []}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        input_error(
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            r#"{"model": "m", "messages": [{"role": "user", "content": "hi"}]}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        output_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            r#"{"id": "x", "model": "m", "choices": []}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        output_error(
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            r#"{"id": "x", "model": "m", "content": "not array"}"#
        ),
        Error::InvalidBody { .. }
    ));
}

#[test]
fn malformed_message_shapes_are_rejected() {
    assert!(matches!(
        input_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            r#"{"model": "m", "messages": [{"role": "wizard", "content": "hi"}]}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        input_error(
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            r#"{"model": "m", "messages": [{"role": "user", "content": 1}]}"#
        ),
        Error::InvalidBody { .. }
    ));
    assert!(matches!(
        input_error(
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            r#"{"model": "m", "max_tokens": 10, "messages": [{"role": "tool", "content": "hi"}]}"#
        ),
        Error::InvalidBody { .. }
    ));
}

#[test]
fn malformed_stream_payloads_are_reported() {
    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        ConversionOptions::default(),
    )
    .unwrap();
    let error = converter.push(b"data: {broken\n\n").unwrap_err();
    assert!(matches!(error, Error::Json { .. }));

    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        ConversionOptions::default(),
    )
    .unwrap();
    let error = converter
        .push(b"event: message_start\ndata: {broken\n\n")
        .unwrap_err();
    assert!(matches!(error, Error::Json { .. }));
}

#[test]
fn stream_converter_rejects_invalid_configurations() {
    assert!(matches!(
        StreamConverter::new(
            Direction::Input,
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
            ConversionOptions::default()
        )
        .unwrap_err(),
        Error::Unsupported { .. }
    ));
    assert!(matches!(
        StreamConverter::new(
            Direction::Output,
            Format::AnthropicMessages,
            Format::AnthropicMessages,
            ConversionOptions::default()
        )
        .unwrap_err(),
        Error::Unsupported { .. }
    ));
}

#[test]
fn stream_without_message_start_is_rejected() {
    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        ConversionOptions::default(),
    )
    .unwrap();
    let error = converter
        .push(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
        .unwrap_err();
    assert!(matches!(error, Error::InvalidBody { .. }));
}

#[test]
fn push_after_finish_is_rejected() {
    let mut converter = StreamConverter::new(
        Direction::Output,
        Format::OpenAiChatCompletions,
        Format::AnthropicMessages,
        ConversionOptions::default(),
    )
    .unwrap();
    converter
        .push(
            b"data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n",
        )
        .unwrap();
    converter.finish().unwrap();
    assert!(matches!(
        converter.push(b"data: [DONE]\n\n").unwrap_err(),
        Error::InvalidSse(_)
    ));
}

#[test]
fn same_format_is_identity() {
    let body = r#"{"totally": "different"}"#;
    let result = convert(
        Direction::Output,
        Format::AnthropicMessages,
        Format::AnthropicMessages,
        body,
    )
    .unwrap();
    assert_eq!(result.body, body);
    assert!(result.losses.is_empty());
    assert!(!result.is_stream);
}

#[test]
fn out_of_range_sampling_values_are_rejected() {
    for body in [
        r#"{"model":"m","max_tokens":1,"temperature":3,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"m","max_tokens":1,"top_p":2,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"m","max_tokens":1,"stop":["a","b","c","d","e"],"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"m","max_tokens":1,"top_logprobs":21,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"m","max_tokens":1,"frequency_penalty":3,"messages":[{"role":"user","content":"hi"}]}"#,
    ] {
        assert!(matches!(
            input_error(
                Format::OpenAiChatCompletions,
                Format::AnthropicMessages,
                body
            ),
            Error::InvalidBody { .. }
        ));
    }
    for body in [
        r#"{"model":"m","max_tokens":1,"temperature":2.5,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"m","max_tokens":1,"top_k":0,"messages":[{"role":"user","content":"hi"}]}"#,
    ] {
        assert!(matches!(
            input_error(
                Format::AnthropicMessages,
                Format::OpenAiChatCompletions,
                body
            ),
            Error::InvalidBody { .. }
        ));
    }
}

#[test]
fn error_bodies_are_detected_in_both_directions() {
    let anthropic = r#"{"type":"error","error":{"type":"api_error","message":"boom"}}"#;
    let result = convert(
        Direction::Input,
        Format::AnthropicMessages,
        Format::OpenAiChatCompletions,
        anthropic,
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&result.body).unwrap();
    assert_eq!(value["error"]["message"], "boom");
}
