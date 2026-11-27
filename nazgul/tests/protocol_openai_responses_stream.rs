//! OpenAI Responses SSE conversion conformance.

mod support;

use nazgul::{ConversionOptions, LossKind};
use serde_json::{Value, json};
use support::*;

fn responses_frame(event: &str, data: Value) -> String {
    event_frame(event, &data)
}

fn responses_response(status: &str, output: Value, usage: Value) -> Value {
    json!({
        "id": "resp_1",
        "object": "response",
        "created_at": 123,
        "status": status,
        "model": "gpt-5",
        "output": output,
        "usage": usage,
        "metadata": {}
    })
}

fn responses_usage() -> Value {
    json!({
        "input_tokens": 10,
        "input_tokens_details": {"cached_tokens": 2, "cache_write_tokens": 1},
        "output_tokens": 5,
        "output_tokens_details": {"reasoning_tokens": 1},
        "total_tokens": 15
    })
}

fn responses_text_stream() -> String {
    let mut body = String::new();
    body.push_str(&responses_frame(
        "response.created",
        json!({
            "type": "response.created",
            "response": responses_response("in_progress", json!([]), Value::Null),
            "sequence_number": 0
        }),
    ));
    body.push_str(&responses_frame(
        "response.in_progress",
        json!({
            "type": "response.in_progress",
            "response": responses_response("in_progress", json!([]), Value::Null),
            "sequence_number": 1
        }),
    ));
    body.push_str(&responses_frame(
        "response.output_item.added",
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {"type": "message", "id": "msg_1", "role": "assistant", "status": "in_progress", "content": []},
            "sequence_number": 2
        }),
    ));
    body.push_str(&responses_frame(
        "response.content_part.added",
        json!({
            "type": "response.content_part.added",
            "item_id": "msg_1",
            "output_index": 0,
            "content_index": 0,
            "part": {"type": "output_text", "text": "", "annotations": [], "logprobs": []},
            "sequence_number": 3
        }),
    ));
    for (sequence, delta) in [(4, "Hel"), (5, "lo")] {
        body.push_str(&responses_frame(
            "response.output_text.delta",
            json!({
                "type": "response.output_text.delta",
                "item_id": "msg_1",
                "output_index": 0,
                "content_index": 0,
                "delta": delta,
                "logprobs": [],
                "sequence_number": sequence
            }),
        ));
    }
    body.push_str(&responses_frame(
        "response.output_text.done",
        json!({
            "type": "response.output_text.done",
            "item_id": "msg_1",
            "output_index": 0,
            "content_index": 0,
            "text": "Hello",
            "logprobs": [],
            "sequence_number": 6
        }),
    ));
    body.push_str(&responses_frame(
        "response.content_part.done",
        json!({
            "type": "response.content_part.done",
            "item_id": "msg_1",
            "output_index": 0,
            "content_index": 0,
            "part": {"type": "output_text", "text": "Hello", "annotations": [], "logprobs": []},
            "sequence_number": 7
        }),
    ));
    body.push_str(&responses_frame(
        "response.output_item.done",
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "Hello", "annotations": [], "logprobs": []}]
            },
            "sequence_number": 8
        }),
    ));
    body.push_str(&responses_frame(
        "response.completed",
        json!({
            "type": "response.completed",
            "response": responses_response(
                "completed",
                json!([{
                    "type": "message",
                    "id": "msg_1",
                    "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": "Hello", "annotations": [], "logprobs": []}]
                }]),
                responses_usage()
            ),
            "sequence_number": 9
        }),
    ));
    body
}

#[test]
fn responses_text_stream_to_openai() {
    let (output, losses) = convert_stream(
        RESPONSES,
        OPENAI,
        &responses_text_stream(),
        &include_usage_options(),
    );
    let stream = validate_openai_stream(&output);
    assert_eq!(stream.message["content"], "Hello");
    assert_eq!(stream.finish_reason.as_deref(), Some("stop"));
    let usage = stream.usage.expect("usage chunk");
    assert_eq!(usage["prompt_tokens"], 10);
    assert_eq!(usage["completion_tokens"], 5);
    assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], 2);
    assert_eq!(usage["completion_tokens_details"]["reasoning_tokens"], 1);
    // Responses message item ids have no Chat representation.
    assert!(has_loss(&losses, "/output/0/id", LossKind::Dropped));
}

#[test]
fn responses_text_stream_to_anthropic() {
    let (output, losses) =
        convert_stream(RESPONSES, ANTHROPIC, &responses_text_stream(), &options());
    let stream = validate_anthropic_stream(&output);
    assert_eq!(stream.message["content"][0]["text"], "Hello");
    assert_eq!(stream.message["stop_reason"], "end_turn");
    assert_eq!(stream.message["usage"]["input_tokens"], 7);
    assert_eq!(stream.message["usage"]["cache_read_input_tokens"], 2);
    assert_eq!(stream.message["usage"]["cache_creation_input_tokens"], 1);
    assert_eq!(stream.message["usage"]["output_tokens"], 5);
    expect_losses(
        &losses,
        &[("/message/usage/input_tokens", LossKind::Synthesized)],
    );
}

#[test]
fn responses_tool_stream_to_anthropic() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"{\\\"x\\\":\",\"sequence_number\":2}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"1}\",\"sequence_number\":3}\n\n",
        "event: response.function_call_arguments.done\ndata: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_1\",\"output_index\":0,\"arguments\":\"{\\\"x\\\":1}\",\"sequence_number\":4}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"x\\\":1}\",\"status\":\"completed\"},\"sequence_number\":5}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":{\"input_tokens\":10,\"input_tokens_details\":{\"cached_tokens\":2,\"cache_write_tokens\":1},\"output_tokens\":5,\"output_tokens_details\":{\"reasoning_tokens\":0},\"total_tokens\":15},\"metadata\":{}},\"sequence_number\":6}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    let stream = validate_anthropic_stream(&output);
    assert_eq!(stream.message["content"][0]["type"], "tool_use");
    assert_eq!(stream.message["content"][0]["input"], json!({"x": 1}));
    assert_eq!(stream.message["stop_reason"], "tool_use");
    expect_losses(
        &losses,
        &[("/message/usage/input_tokens", LossKind::Synthesized)],
    );
}

#[test]
fn responses_reasoning_stream_to_anthropic_keeps_signature() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[],\"encrypted_content\":\"enc\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"rea\",\"sequence_number\":2}\n\n",
        "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"son\",\"sequence_number\":3}\n\n",
        "event: response.reasoning_summary_text.done\ndata: {\"type\":\"response.reasoning_summary_text.done\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"text\":\"reason\",\"sequence_number\":4}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"reason\"}],\"encrypted_content\":\"enc\",\"status\":\"completed\"},\"sequence_number\":5}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":6}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    let stream = validate_anthropic_stream(&output);
    assert_eq!(stream.message["content"][0]["type"], "thinking");
    assert_eq!(stream.message["content"][0]["thinking"], "reason");
    assert_eq!(stream.message["content"][0]["signature"], "enc");
    // The completed response carries no usage; zero usage is emitted.
    assert_eq!(stream.message["usage"]["output_tokens"], 0);
    expect_losses(
        &losses,
        &[
            ("/message/usage/input_tokens", LossKind::Synthesized),
            ("/response/usage", LossKind::Synthesized),
        ],
    );
}

#[test]
fn openai_text_stream_to_responses() {
    let body = concat!(
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hel\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\",\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15,\"prompt_tokens_details\":{\"cached_tokens\":2},\"completion_tokens_details\":{\"reasoning_tokens\":1}}}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, losses) = convert_stream(OPENAI, RESPONSES, body, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let completed = frames
        .iter()
        .find(|(_, data)| data["type"] == "response.completed")
        .map(|(_, data)| &data["response"])
        .expect("response.completed");
    assert_eq!(completed["id"], "chatcmpl-1");
    assert_eq!(completed["created_at"], 456);
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["output"][0]["type"], "message");
    assert_eq!(completed["output"][0]["content"][0]["text"], "Hello");
    assert_eq!(completed["usage"]["input_tokens"], 10);
    assert_eq!(
        completed["usage"]["input_tokens_details"]["cached_tokens"],
        2
    );
    assert_eq!(completed["usage"]["output_tokens"], 5);
    // The Responses usage object requires a cache-write counter that the Chat
    // source stream did not report; items and response metadata are synthesized.
    for path in [
        "/usage/input_tokens_details/cache_write_tokens",
        "/output/0/id",
        "/parallel_tool_calls",
        "/tool_choice",
        "/tools",
    ] {
        assert!(
            has_loss(&losses, path, LossKind::Synthesized),
            "missing synthesized loss at {path}: {}",
            describe_losses(&losses)
        );
    }
}

#[test]
fn anthropic_text_and_tool_stream_to_responses() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"f\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\":1}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let completed = frames
        .iter()
        .find(|(_, data)| data["type"] == "response.completed")
        .map(|(_, data)| &data["response"])
        .expect("response.completed");
    assert_eq!(completed["id"], "msg_1");
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["output"][0]["type"], "message");
    assert_eq!(completed["output"][0]["content"][0]["text"], "Hello");
    assert_eq!(completed["output"][1]["type"], "function_call");
    assert_eq!(completed["output"][1]["call_id"], "toolu_1");
    assert_eq!(completed["output"][1]["arguments"], "{\"x\":1}");
    assert_eq!(completed["usage"]["input_tokens"], 10);
    assert_eq!(completed["usage"]["output_tokens"], 5);
    expect_losses(&losses, &[("/created_at", LossKind::Synthesized)]);
}

#[test]
fn anthropic_thinking_stream_to_responses_keeps_signature() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"reason\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"enc\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"answer\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, losses) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let completed = frames
        .iter()
        .find(|(_, data)| data["type"] == "response.completed")
        .map(|(_, data)| &data["response"])
        .expect("response.completed");
    assert_eq!(completed["output"][0]["type"], "reasoning");
    assert_eq!(completed["output"][0]["content"][0]["text"], "reason");
    assert_eq!(completed["output"][0]["encrypted_content"], "enc");
    assert_eq!(completed["output"][1]["type"], "message");
    assert_eq!(completed["output"][1]["content"][0]["text"], "answer");
    expect_losses(&losses, &[("/created_at", LossKind::Synthesized)]);
}

#[test]
fn responses_terminates_short_streams_with_an_error() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]},\"sequence_number\":1}\n\n",
        "event: response.content_part.added\ndata: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\",\"annotations\":[],\"logprobs\":[]},\"sequence_number\":2}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Hi\",\"logprobs\":[],\"sequence_number\":3}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, body, &options());
    assert!(!output.contains("[DONE]"));
    let frames = json_frames(&output);
    let error = frames.last().expect("an error frame").1.clone();
    assert_eq!(error["error"]["type"], "api_error");
    assert_eq!(error["error"]["code"], "stream_truncated");
    expect_losses(&losses, &[("/status", LossKind::Synthesized)]);
}

#[test]
fn stream_errors_are_converted_in_all_directions() {
    let responses_error = concat!(
        "event: error\ndata: {\"type\":\"error\",\"code\":\"server_error\",\"message\":\"boom\",\"param\":null,\"sequence_number\":0}\n\n"
    );
    let (output, _) = convert_stream(RESPONSES, OPENAI, responses_error, &options());
    let error: Value = serde_json::from_str(&json_frames(&output)[0].1.to_string()).unwrap();
    assert_eq!(error["error"]["message"], "boom");
    validate_openai_error(&error);

    let (output, _) = convert_stream(RESPONSES, ANTHROPIC, responses_error, &options());
    let error = json_frames(&output)[0].1.clone();
    assert_eq!(error["error"]["message"], "boom");
    validate_anthropic_error(&error);

    let openai_error = concat!(
        "data: {\"error\":{\"message\":\"bad\",\"type\":\"invalid_request_error\",\"param\":null,\"code\":null}}\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, openai_error, &options());
    let frames = support::responses::validate_responses_stream(&output);
    assert_eq!(frames[0].0.as_deref(), Some("error"));
    assert_eq!(frames[0].1["message"], "bad");

    let anthropic_error = concat!(
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n"
    );
    let (output, _) = convert_stream(ANTHROPIC, RESPONSES, anthropic_error, &options());
    let frames = support::responses::validate_responses_stream(&output);
    assert_eq!(frames[0].0.as_deref(), Some("error"));
    assert_eq!(frames[0].1["message"], "busy");
}

#[test]
fn responses_streams_are_bytewise_invariant() {
    let input = responses_text_stream();
    let whole = convert_stream(RESPONSES, OPENAI, &input, &options()).0;
    let bytewise = convert_stream_bytewise(RESPONSES, OPENAI, &input, &options()).0;
    assert_eq!(whole, bytewise);

    let input = responses_text_stream();
    let whole = convert_stream(RESPONSES, ANTHROPIC, &input, &options()).0;
    let bytewise = convert_stream_bytewise(RESPONSES, ANTHROPIC, &input, &options()).0;
    assert_eq!(whole, bytewise);
}

#[test]
fn strict_stream_mode_rejects_lossy_responses() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"custom_tool_call\",\"id\":\"ctc_1\",\"call_id\":\"call_1\",\"name\":\"code\",\"input\":\"print(1)\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":2}\n\n"
    );
    let result = convert_stream_result(
        RESPONSES,
        OPENAI,
        body,
        &ConversionOptions {
            strict: true,
            ..options()
        },
    );
    assert!(matches!(result, Err(nazgul::Error::Lossy { .. })));
}

#[test]
fn responses_tool_stream_to_openai() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"{\\\"x\\\":\",\"sequence_number\":2}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"1}\",\"sequence_number\":3}\n\n",
        "event: response.function_call_arguments.done\ndata: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_1\",\"output_index\":0,\"arguments\":\"{\\\"x\\\":1}\",\"sequence_number\":4}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"f\",\"arguments\":\"{\\\"x\\\":1}\",\"status\":\"completed\"},\"sequence_number\":5}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":6}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, OPENAI, body, &options());
    let stream = validate_openai_stream(&output);
    assert_eq!(stream.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(stream.message["tool_calls"][0]["id"], "call_1");
    assert_eq!(stream.message["tool_calls"][0]["function"]["name"], "f");
    let arguments = stream.message["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(arguments).unwrap(),
        json!({"x": 1})
    );
    expect_losses(&losses, &[]);
}

#[test]
fn openai_tool_stream_to_responses() {
    let body = concat!(
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"f\",\"arguments\":\"\"}}]},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"x\\\":1}\"}}]},\"finish_reason\":null,\"logprobs\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":456,\"model\":\"gpt-5\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\",\"logprobs\":null}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (output, _) = convert_stream(OPENAI, RESPONSES, body, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let completed = frames
        .iter()
        .find(|(_, data)| data["type"] == "response.completed")
        .map(|(_, data)| &data["response"])
        .expect("response.completed");
    assert_eq!(completed["output"][0]["type"], "function_call");
    assert_eq!(completed["output"][0]["call_id"], "call_1");
    assert_eq!(completed["output"][0]["arguments"], "{\"x\":1}");
}

#[test]
fn responses_reasoning_stream_respects_drop_configuration() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[],\"encrypted_content\":\"enc\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"reason\",\"sequence_number\":2}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"reason\"}],\"encrypted_content\":\"enc\",\"status\":\"completed\"},\"sequence_number\":3}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]},\"sequence_number\":4}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":1,\"content_index\":0,\"delta\":\"answer\",\"logprobs\":[],\"sequence_number\":5}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"answer\",\"annotations\":[],\"logprobs\":[]}]},\"sequence_number\":6}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":7}\n\n"
    );
    let (output, losses) = convert_stream_with_options(
        RESPONSES,
        OPENAI,
        body,
        ConversionOptions {
            thinking: nazgul::ThinkingField::Drop,
            ..options()
        },
    );
    let stream = validate_openai_stream(&output);
    assert_eq!(stream.message["content"], "answer");
    assert!(stream.message.get("reasoning_content").is_none());
    assert!(
        losses.iter().any(
            |loss| loss.description.contains("reasoning field is disabled")
                || loss.description.contains("thinking signature")
        ),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn anthropic_redacted_thinking_to_responses() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"enc\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":0}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (output, _) = convert_stream(ANTHROPIC, RESPONSES, body, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let completed = frames
        .iter()
        .find(|(_, data)| data["type"] == "response.completed")
        .map(|(_, data)| &data["response"])
        .expect("response.completed");
    assert_eq!(completed["output"][0]["type"], "reasoning");
    assert_eq!(completed["output"][0]["encrypted_content"], "enc");
    assert!(completed["output"][0].get("content").is_none());
}

#[test]
fn responses_refusal_stream_to_anthropic_is_approximated() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]},\"sequence_number\":1}\n\n",
        "event: response.refusal.delta\ndata: {\"type\":\"response.refusal.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"no\",\"sequence_number\":2}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"refusal\",\"refusal\":\"no\"}]},\"sequence_number\":3}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":4}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    let stream = validate_anthropic_stream(&output);
    assert_eq!(stream.message["content"][0]["type"], "text");
    assert_eq!(stream.message["content"][0]["text"], "no");
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("refusal")),
        "{}",
        describe_losses(&losses)
    );
}

#[test]
fn responses_stream_usage_is_omitted_by_default_for_openai() {
    let (output, _) = convert_stream(RESPONSES, OPENAI, &responses_text_stream(), &options());
    let stream = validate_openai_stream(&output);
    assert!(stream.usage.is_none());
}

#[test]
fn responses_custom_tool_stream_to_anthropic_wraps_input() {
    let body = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"in_progress\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":0}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"custom_tool_call\",\"id\":\"ctc_1\",\"call_id\":\"call_1\",\"name\":\"code\",\"input\":\"\",\"status\":\"in_progress\"},\"sequence_number\":1}\n\n",
        "event: response.custom_tool_call_input.delta\ndata: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_1\",\"output_index\":0,\"delta\":\"print(\",\"sequence_number\":2}\n\n",
        "event: response.custom_tool_call_input.delta\ndata: {\"type\":\"response.custom_tool_call_input.delta\",\"item_id\":\"ctc_1\",\"output_index\":0,\"delta\":\"1)\",\"sequence_number\":3}\n\n",
        "event: response.custom_tool_call_input.done\ndata: {\"type\":\"response.custom_tool_call_input.done\",\"item_id\":\"ctc_1\",\"output_index\":0,\"input\":\"print(1)\",\"sequence_number\":4}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"custom_tool_call\",\"id\":\"ctc_1\",\"call_id\":\"call_1\",\"name\":\"code\",\"input\":\"print(1)\",\"status\":\"completed\"},\"sequence_number\":5}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"created_at\":123,\"status\":\"completed\",\"model\":\"gpt-5\",\"output\":[],\"usage\":null,\"metadata\":{}},\"sequence_number\":6}\n\n"
    );
    let (output, losses) = convert_stream(RESPONSES, ANTHROPIC, body, &options());
    let stream = validate_anthropic_stream(&output);
    assert_eq!(stream.message["content"][0]["type"], "tool_use");
    assert_eq!(stream.message["content"][0]["name"], "code");
    assert_eq!(
        stream.message["content"][0]["input"],
        json!({"input": "print(1)"})
    );
    assert_eq!(stream.message["stop_reason"], "tool_use");
    assert!(
        losses
            .iter()
            .any(|loss| loss.kind == LossKind::Approximated
                && loss.description.contains("custom tool")),
        "{}",
        describe_losses(&losses)
    );
}
