//! Regression cases for OpenAI Responses request and response conversions.
//!
//! The fixtures are minimized wire-format samples covering parallel tool calls,
//! trailing tool calls, Chat token log probabilities and truncated streams.
//! Every test is offline and deterministic.

mod support;

use serde_json::Value;
use support::*;

/// Responses request that replays a parallel tool-call turn.
const PARALLEL_TOOL_REPLAY_RESPONSES: &str = r#"{
  "model": "deepseek-flash",
  "reasoning": {"effort": "none"},
  "input": [
    {"role": "user", "content": "hi"},
    {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
    {"type": "function_call", "call_id": "c2", "name": "g", "arguments": "{}"},
    {"type": "function_call_output", "call_id": "c1", "output": "ok1"},
    {"type": "function_call_output", "call_id": "c2", "output": "ok2"}
  ]
}"#;

/// Responses request that ends with a function call and no output.
const TRAILING_FUNCTION_CALL_RESPONSES: &str = r#"{
  "model": "deepseek-flash",
  "input": [
    {"role": "user", "content": "hi"},
    {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"}
  ]
}"#;

/// Chat Completions response with token log probabilities.
/// The prompt was "Say hello in one word.".
const CHAT_LOGPROBS_RESPONSE: &str = r#"{
  "id": "3cdb9719-b071-4df2-a9fb-304ca2b64ae4",
  "object": "chat.completion",
  "created": 1795606392,
  "model": "deepseek-flash",
  "choices": [
    {
      "index": 0,
      "message": {"role": "assistant", "content": "Hello"},
      "logprobs": {
        "content": [
          {
            "token": "Hello",
            "logprob": 0.0,
            "bytes": [72, 101, 108, 108, 111],
            "top_logprobs": [
              {"token": "Hello", "logprob": 0.0, "bytes": [72, 101, 108, 108, 111]},
              {"token": " Hello", "logprob": -9999.0, "bytes": [32, 72, 101, 108, 108, 111]}
            ]
          }
        ]
      },
      "finish_reason": "stop"
    }
  ],
  "usage": {
    "prompt_tokens": 9,
    "completion_tokens": 1,
    "total_tokens": 10,
    "prompt_tokens_details": {"cached_tokens": 0},
    "completion_tokens_details": {"reasoning_tokens": 0}
  }
}"#;

/// Prefix of a Chat Completions SSE stream cut at a chunk boundary after the
/// first content delta: no `finish_reason` and no `data: [DONE]`, as seen when
/// the upstream connection drops mid-answer.
const TRUNCATED_CHAT_STREAM: &str = concat!(
    "data: {\"id\":\"e53caadb-5eaa-4f09-8813-0ad66f038822\",\"object\":\"chat.completion.chunk\",\"created\":1795606202,\"model\":\"deepseek-flash\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"e53caadb-5eaa-4f09-8813-0ad66f038822\",\"object\":\"chat.completion.chunk\",\"created\":1795606202,\"model\":\"deepseek-flash\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"17\"},\"finish_reason\":null}]}\n\n"
);

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).expect("fixture must be valid JSON")
}

/// A Chat Completions assistant message with `tool_calls` must be followed
/// immediately by one `tool` message per `tool_call_id`. Responses represents
/// parallel calls as consecutive items, so the conversion must group them into
/// one assistant message; otherwise providers reject the request with
/// "assistant message with 'tool_calls' must be followed by tool messages".
#[test]
fn parallel_function_call_replay_must_group_chat_tool_calls() {
    let request = fixture(PARALLEL_TOOL_REPLAY_RESPONSES);
    support::responses::validate_responses_request(&request);

    let (body, losses) = convert_input(RESPONSES, OPENAI, &request);
    validate_openai_request(&body);
    assert!(
        losses.is_empty(),
        "the parallel replay should convert without losses; reported:\n    {}",
        describe_losses(&losses)
    );

    let messages = array(&body["messages"], "/messages");
    let assistants: Vec<&Value> = messages
        .iter()
        .filter(|message| message["role"] == "assistant")
        .collect();
    assert_eq!(
        assistants.len(),
        1,
        "Responses→Chat must keep one assistant turn when replaying parallel function calls: \
         both tool calls belong to the single assistant message, immediately followed by the two \
         tool messages (OpenAI Chat Completions tool-call protocol; a body with one assistant \
         message per call is rejected with 'insufficient tool messages following tool_calls \
         message')\nbody: {}",
        body
    );
    let calls = array(&assistants[0]["tool_calls"], "/messages/1/tool_calls");
    assert_eq!(
        calls.len(),
        2,
        "both function calls must be grouped: {body}"
    );
    assert_openai_tool_pairing(&body);
}

/// The same grouping rule applies to Anthropic Messages: c1's real output must
/// keep following its `tool_use`. If the calls become separate assistant
/// messages, the output for the first call would be dropped and replaced with a
/// synthesized `is_error` tool_result.
#[test]
fn parallel_function_call_replay_must_preserve_anthropic_tool_results() {
    let request = fixture(PARALLEL_TOOL_REPLAY_RESPONSES);
    let (body, losses) = convert_input(RESPONSES, ANTHROPIC, &request);
    validate_anthropic_request(&body);

    let mut results = Vec::new();
    for message in array(&body["messages"], "/messages") {
        for block in array(&message["content"], "/messages/*/content") {
            if block["type"] == "tool_result" {
                results.push(block.clone());
            }
        }
    }
    let c1 = results
        .iter()
        .find(|block| block["tool_use_id"] == "c1")
        .unwrap_or_else(|| {
            panic!(
                "c1 lost its tool_result entirely; reported losses:\n    {}\nbody: {body}",
                describe_losses(&losses)
            )
        });
    assert_eq!(
        c1["content"], "ok1",
        "the real output of tool call c1 must survive the parallel replay; it was replaced by a \
         synthesized is_error tool_result because the call and its result ended up in different \
         assistant turns (Anthropic Messages: tool_result must directly follow its tool_use)"
    );
    assert!(
        c1["is_error"].as_bool() != Some(true),
        "a successful tool result must not be reported as an error: {c1}"
    );
    assert_eq!(results.len(), 2, "both tool results must be kept: {body}");
}

/// A Responses replay that ends with a `function_call` and no
/// `function_call_output` leaves a Chat assistant message whose `tool_calls`
/// are never answered. Providers reject that body with "insufficient tool
/// messages following tool_calls message"; the conversion must synthesize a
/// tool response (as the Anthropic path does) and report the loss.
#[test]
fn trailing_function_call_must_get_a_chat_tool_response() {
    let request = fixture(TRAILING_FUNCTION_CALL_RESPONSES);
    support::responses::validate_responses_request(&request);
    let (body, losses) = convert_input(RESPONSES, OPENAI, &request);
    validate_openai_request(&body);

    let messages = array(&body["messages"], "/messages");
    let last = messages.last().expect("messages");
    let repaired = last["role"] == "tool" && last["tool_call_id"] == "c1";
    let documented = losses.iter().any(|loss| {
        matches!(
            loss.kind,
            nazgul::LossKind::Synthesized | nazgul::LossKind::Invalid
        )
    });
    assert!(
        repaired || documented,
        "a Chat request must never end with an unanswered assistant tool_calls message: either \
         append a synthesized tool response for c1 (as the Anthropic encoder does) or report a \
         loss; the current body ends with role {:?} and reports no loss (providers reject it with \
         'insufficient tool messages following tool_calls message')\nbody: {}",
        last["role"],
        body
    );
}

/// Chat Completions returns per-token log probabilities in
/// `choices[].logprobs`; the Responses `output_text` content part has a
/// `logprobs` field for the same data, so Chat→Responses must preserve it.
#[test]
fn chat_logprobs_must_survive_chat_to_responses() {
    let response = fixture(CHAT_LOGPROBS_RESPONSE);
    validate_openai_completion(&response);

    let (body, losses) = convert_output(OPENAI, RESPONSES, &response);
    support::responses::validate_responses_response(&body);

    let part = &body["output"][0]["content"][0];
    assert_eq!(part["type"], "output_text");
    assert!(
        !array(&part["logprobs"], "/output/0/content/0/logprobs").is_empty(),
        "Responses output_text.logprobs can represent Chat token logprobs, but the field was \
         emptied; reported losses:\n    {}\nbody: {body}",
        describe_losses(&losses)
    );
    assert!(
        !describe_losses(&losses).contains("Anthropic Messages"),
        "the loss must name the actual target protocol (OpenAI Responses), not Anthropic Messages:\n    {}",
        describe_losses(&losses)
    );
}

/// An upstream SSE stream that ends without its terminator (`finish_reason`
/// plus `[DONE]` for Chat, `message_stop` for Anthropic) was truncated, not
/// completed. The Responses protocol reports such responses as
/// `response.incomplete` or `response.failed`; emitting `response.completed`
/// with `status: "completed"` hides the truncation from the client.
#[test]
fn truncated_chat_stream_must_not_report_completed() {
    let (output, _losses) = convert_stream(OPENAI, RESPONSES, TRUNCATED_CHAT_STREAM, &options());
    let frames = support::responses::validate_responses_stream(&output);
    let (event, data) = frames.last().expect("terminal event");
    let status = &data["response"]["status"];
    assert!(
        event.as_deref() != Some("response.completed") || status != "completed",
        "a Chat stream without finish_reason or [DONE] is an incomplete response; the Responses \
         client must see response.incomplete (or response.failed), not {event:?} with status \
         {status} (Responses streaming events: response.completed means the response is complete, \
         response.incomplete means it was not fully generated)\nstream:\n{output}"
    );
}
