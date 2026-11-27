use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    ConversionOptions, Direction, Error, Format, Loss,
    convert::{SseTranscoder, service_tier_to_openai_response},
    ir::{StopReason, Usage},
    loss::LossCollector,
    sse::{SseEvent, event_frame},
    util::{
        Ctx, as_object, get_array, get_object, get_string, get_u64, join_path, required_string,
    },
};

use super::super::response::{
    encode_cache_diagnostics, encode_status, encode_tool_usage, encode_usage, response_object,
};

fn next_sequence(sequence: &mut u64, data: &mut Value) {
    if let Some(map) = data.as_object_mut() {
        map.insert("sequence_number".into(), Value::Number((*sequence).into()));
    }
    *sequence += 1;
}

fn responses_created(
    sequence: &mut u64,
    id: &str,
    model: &str,
    created: i64,
    status: &str,
) -> String {
    let mut data = json!({
        "type": "response.created",
        "response": response_object(id, model, created, status, None, Vec::new(), None, None)
    });
    next_sequence(sequence, &mut data);
    event_frame("response.created", &data.to_string())
}

fn responses_in_progress(sequence: &mut u64, id: &str, model: &str, created: i64) -> String {
    let mut data = json!({
        "type": "response.in_progress",
        "response": response_object(id, model, created, "in_progress", None, Vec::new(), None, None)
    });
    next_sequence(sequence, &mut data);
    event_frame("response.in_progress", &data.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Text,
    Refusal,
}

struct MessagePart {
    kind: PartKind,
    text: String,
    logprobs: Vec<Value>,
    added: bool,
}

struct MessageState {
    id: String,
    parts: Vec<MessagePart>,
    open_part: Option<usize>,
    done: bool,
}

struct ReasoningState {
    id: String,
    text: String,
    encrypted: Option<String>,
    part_open: bool,
    done: bool,
}

struct ToolState {
    id: String,
    call_id: String,
    name: String,
    arguments: String,
    custom: bool,
    source_path: String,
    /// Shared direct tool caller (`{"type":"direct"}`).
    caller: Option<Value>,
    /// Anthropic `content_block_start` carried an empty `input` object. With
    /// no argument deltas this is exactly `{}` and needs no synthesized loss.
    empty_input: bool,
    done: bool,
}

enum ItemState {
    Message(MessageState),
    Reasoning(ReasoningState),
    Tool(ToolState),
}

impl ItemState {
    fn render(&self, incomplete: bool) -> Value {
        let status = if incomplete {
            "incomplete"
        } else {
            "completed"
        };
        match self {
            Self::Message(message) => {
                let content: Vec<Value> = message
                    .parts
                    .iter()
                    .map(|part| match part.kind {
                        PartKind::Text => json!({
                            "type": "output_text",
                            "text": part.text.clone(),
                            "annotations": [],
                            "logprobs": part.logprobs.clone()
                        }),
                        PartKind::Refusal => {
                            json!({"type": "refusal", "refusal": part.text.clone()})
                        }
                    })
                    .collect();
                json!({
                    "type": "message",
                    "id": message.id.clone(),
                    "role": "assistant",
                    "status": status,
                    "content": content
                })
            }
            Self::Reasoning(reasoning) => super::super::items::reasoning(
                &reasoning.id,
                &reasoning.text,
                reasoning.encrypted.as_deref(),
                status,
            ),
            Self::Tool(tool) => {
                let mut item = if tool.custom {
                    super::super::items::custom_tool_call(
                        &tool.id,
                        &tool.call_id,
                        &tool.name,
                        &tool.arguments,
                        status,
                    )
                } else {
                    super::super::items::function_call(
                        &tool.id,
                        &tool.call_id,
                        &tool.name,
                        &tool.arguments,
                        status,
                    )
                };
                if let Some(caller) = &tool.caller
                    && let Some(map) = item.as_object_mut()
                {
                    map.insert("caller".into(), caller.clone());
                }
                item
            }
        }
    }
}

/// Response stream delta/done events use the reduced `ResponseLogProb` shape
/// (`token`, `logprob`, `top_logprobs`); `bytes` only belongs to the stored
/// content-part/LogProb snapshots.
fn event_logprobs(entries: &[Value]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|entry| {
                let mut map = entry.as_object().cloned().unwrap_or_default();
                map.remove("bytes");
                if let Some(Value::Array(tops)) = map.get_mut("top_logprobs") {
                    for top in tops {
                        if let Some(top) = top.as_object_mut() {
                            top.remove("bytes");
                        }
                    }
                }
                Value::Object(map)
            })
            .collect(),
    )
}

struct ResponsesEmission {
    sequence: u64,
    items: Vec<ItemState>,
    item_counter: u64,
    current_message: Option<usize>,
    current_reasoning: Option<usize>,
    id: String,
    model: String,
    created: i64,
    started: bool,
    /// Anthropic streams learn the final stop reason after content items have
    /// closed; delay `output_item.done` so final item statuses are accurate.
    defer_item_done: bool,
    deferred_item_done: Vec<usize>,
    incomplete: bool,
    service_tier: Option<String>,
    moderation: Option<Value>,
    cache_diagnostics: Option<crate::ir::CacheDiagnostics>,
    stop_source_path: Option<String>,
    usage: Usage,
    audio_emitted: bool,
    audio_transcript_emitted: bool,
}

impl ResponsesEmission {
    fn new() -> Self {
        Self {
            sequence: 0,
            items: Vec::new(),
            item_counter: 0,
            current_message: None,
            current_reasoning: None,
            id: String::new(),
            model: String::new(),
            created: 0,
            started: false,
            defer_item_done: false,
            deferred_item_done: Vec::new(),
            incomplete: false,
            service_tier: None,
            moderation: None,
            cache_diagnostics: None,
            stop_source_path: None,
            usage: Usage::default(),
            audio_emitted: false,
            audio_transcript_emitted: false,
        }
    }

    fn start(
        &mut self,
        id: &str,
        model: &str,
        created: i64,
        service_tier: Option<String>,
    ) -> String {
        if self.started {
            return String::new();
        }
        self.id = id.to_owned();
        self.model = model.to_owned();
        self.created = created;
        self.service_tier = service_tier;
        self.started = true;
        let mut output = responses_created(
            &mut self.sequence,
            &self.id,
            &self.model,
            created,
            "in_progress",
        );
        output.push_str(&responses_in_progress(
            &mut self.sequence,
            &self.id,
            &self.model,
            created,
        ));
        output
    }

    fn item_added(&mut self, index: usize) -> String {
        let mut item = self.items[index].render(false);
        if let Some(map) = item.as_object_mut() {
            map.insert("status".into(), Value::String("in_progress".into()));
            match &self.items[index] {
                ItemState::Message(_) => {
                    map.insert("content".into(), Value::Array(Vec::new()));
                }
                ItemState::Reasoning(_) => {
                    map.insert("content".into(), Value::Array(Vec::new()));
                    map.insert("summary".into(), Value::Array(Vec::new()));
                }
                ItemState::Tool(tool) => {
                    let field = if tool.custom { "input" } else { "arguments" };
                    map.insert(field.into(), Value::String(String::new()));
                }
            }
        }
        let mut data = json!({
            "type": "response.output_item.added",
            "output_index": index,
            "item": item
        });
        next_sequence(&mut self.sequence, &mut data);
        event_frame("response.output_item.added", &data.to_string())
    }

    fn item_done(&mut self, index: usize) -> String {
        if self.defer_item_done {
            if !self.deferred_item_done.contains(&index) {
                self.deferred_item_done.push(index);
            }
            return String::new();
        }
        self.item_done_frame(index)
    }

    fn item_done_frame(&mut self, index: usize) -> String {
        let mut data = json!({
            "type": "response.output_item.done",
            "output_index": index,
            "item": self.items[index].render(self.incomplete)
        });
        next_sequence(&mut self.sequence, &mut data);
        event_frame("response.output_item.done", &data.to_string())
    }

    fn flush_deferred_item_done(&mut self) -> String {
        let indices = std::mem::take(&mut self.deferred_item_done);
        let mut output = String::new();
        for index in indices {
            output.push_str(&self.item_done_frame(index));
        }
        output
    }

    fn close_message(&mut self) -> String {
        let Some(index) = self.current_message.take() else {
            return String::new();
        };
        let mut output = self.close_part(index);
        if let ItemState::Message(message) = &mut self.items[index] {
            message.done = true;
        }
        output.push_str(&self.item_done(index));
        output
    }

    fn close_reasoning(&mut self) -> String {
        let Some(index) = self.current_reasoning.take() else {
            return String::new();
        };
        let mut output = self.close_reasoning_part(index);
        if let ItemState::Reasoning(reasoning) = &mut self.items[index] {
            reasoning.done = true;
        }
        output.push_str(&self.item_done(index));
        output
    }

    fn close_part(&mut self, index: usize) -> String {
        let Some(ItemState::Message(message)) = self.items.get_mut(index) else {
            return String::new();
        };
        let Some(part_index) = message.open_part.take() else {
            return String::new();
        };
        let part = &mut message.parts[part_index];
        let item_id = message.id.clone();
        let (event, data) = match part.kind {
            PartKind::Text => (
                "response.output_text.done",
                json!({
                    "type": "response.output_text.done",
                    "item_id": item_id,
                    "output_index": index,
                    "content_index": part_index,
                    "text": part.text,
                    "logprobs": event_logprobs(&part.logprobs)
                }),
            ),
            PartKind::Refusal => (
                "response.refusal.done",
                json!({
                    "type": "response.refusal.done",
                    "item_id": item_id,
                    "output_index": index,
                    "content_index": part_index,
                    "refusal": part.text
                }),
            ),
        };
        let mut output = String::new();
        let mut data = data;
        next_sequence(&mut self.sequence, &mut data);
        output.push_str(&event_frame(event, &data.to_string()));
        let mut done = json!({
            "type": "response.content_part.done",
            "item_id": item_id,
            "output_index": index,
            "content_index": part_index,
            "part": self.part_json(index, part_index)
        });
        next_sequence(&mut self.sequence, &mut done);
        output.push_str(&event_frame(
            "response.content_part.done",
            &done.to_string(),
        ));
        output
    }

    fn close_reasoning_part(&mut self, index: usize) -> String {
        let Some(ItemState::Reasoning(reasoning)) = self.items.get_mut(index) else {
            return String::new();
        };
        if !reasoning.part_open {
            return String::new();
        }
        reasoning.part_open = false;
        let item_id = reasoning.id.clone();
        let text = reasoning.text.clone();
        let mut output = String::new();
        let mut done = json!({
            "type": "response.reasoning_text.done",
            "item_id": item_id,
            "output_index": index,
            "content_index": 0,
            "text": text
        });
        next_sequence(&mut self.sequence, &mut done);
        output.push_str(&event_frame(
            "response.reasoning_text.done",
            &done.to_string(),
        ));
        let mut part = json!({
            "type": "response.content_part.done",
            "item_id": item_id,
            "output_index": index,
            "content_index": 0,
            "part": {"type": "reasoning_text", "text": text}
        });
        next_sequence(&mut self.sequence, &mut part);
        output.push_str(&event_frame(
            "response.content_part.done",
            &part.to_string(),
        ));
        output
    }

    fn part_json(&self, index: usize, part_index: usize) -> Value {
        let Some(ItemState::Message(message)) = self.items.get(index) else {
            return Value::Null;
        };
        let Some(part) = message.parts.get(part_index) else {
            return Value::Null;
        };
        match part.kind {
            PartKind::Text => json!({
                "type": "output_text",
                "text": part.text,
                "annotations": [],
                "logprobs": part.logprobs
            }),
            PartKind::Refusal => json!({"type": "refusal", "refusal": part.text}),
        }
    }

    fn text(&mut self, text: &str, kind: PartKind, logprobs: &[Value]) -> String {
        let mut output = String::new();
        if self.current_message.is_none() {
            output.push_str(&self.close_reasoning());
            output.push_str(&self.open_message());
        }
        let index = self.current_message.expect("opened above");
        let open_kind = match &self.items[index] {
            ItemState::Message(message) => message
                .open_part
                .map(|part_index| message.parts[part_index].kind),
            _ => None,
        };
        if open_kind.is_some_and(|open| open != kind) {
            output.push_str(&self.close_part(index));
        }
        let part_index = {
            let ItemState::Message(message) = &mut self.items[index] else {
                return output;
            };
            match message.open_part {
                Some(part_index) => part_index,
                None => {
                    message.parts.push(MessagePart {
                        kind,
                        text: String::new(),
                        logprobs: Vec::new(),
                        added: false,
                    });
                    let part_index = message.parts.len() - 1;
                    message.open_part = Some(part_index);
                    part_index
                }
            }
        };
        if !self
            .items
            .get(index)
            .and_then(|item| match item {
                ItemState::Message(message) => message.parts.get(part_index),
                _ => None,
            })
            .is_some_and(|part| part.added)
        {
            let item_id = self.message_id(index);
            let mut added = json!({
                "type": "response.content_part.added",
                "item_id": item_id,
                "output_index": index,
                "content_index": part_index,
                "part": match kind {
                    PartKind::Text => json!({
                        "type": "output_text",
                        "text": "",
                        "annotations": [],
                        "logprobs": []
                    }),
                    PartKind::Refusal => json!({"type": "refusal", "refusal": ""}),
                }
            });
            next_sequence(&mut self.sequence, &mut added);
            output.push_str(&event_frame(
                "response.content_part.added",
                &added.to_string(),
            ));
            if let Some(ItemState::Message(message)) = self.items.get_mut(index)
                && let Some(part) = message.parts.get_mut(part_index)
            {
                part.added = true;
            }
        }
        if let Some(ItemState::Message(message)) = self.items.get_mut(index)
            && let Some(part) = message.parts.get_mut(part_index)
        {
            part.text.push_str(text);
            part.logprobs.extend_from_slice(logprobs);
        }
        let item_id = self.message_id(index);
        let mut data = match kind {
            PartKind::Text => json!({
                "type": "response.output_text.delta",
                "item_id": item_id,
                "output_index": index,
                "content_index": part_index,
                "delta": text,
                "logprobs": event_logprobs(logprobs)
            }),
            PartKind::Refusal => json!({
                "type": "response.refusal.delta",
                "item_id": item_id,
                "output_index": index,
                "content_index": part_index,
                "delta": text
            }),
        };
        next_sequence(&mut self.sequence, &mut data);
        let event = match kind {
            PartKind::Text => "response.output_text.delta",
            PartKind::Refusal => "response.refusal.delta",
        };
        output.push_str(&event_frame(event, &data.to_string()));
        output
    }

    fn open_message(&mut self) -> String {
        let id = format!("msg_{}", self.item_counter);
        self.item_counter += 1;
        let index = self.items.len();
        self.items.push(ItemState::Message(MessageState {
            id,
            parts: Vec::new(),
            open_part: None,
            done: false,
        }));
        self.current_message = Some(index);
        self.item_added(index)
    }

    fn open_reasoning(&mut self) -> String {
        let mut output = self.close_message();
        let id = format!("rs_{}", self.item_counter);
        self.item_counter += 1;
        let index = self.items.len();
        self.items.push(ItemState::Reasoning(ReasoningState {
            id,
            text: String::new(),
            encrypted: None,
            part_open: false,
            done: false,
        }));
        self.current_reasoning = Some(index);
        output.push_str(&self.item_added(index));
        output
    }

    fn close_message_part(&mut self) -> String {
        let Some(index) = self.current_message else {
            return String::new();
        };
        self.close_part(index)
    }

    fn open_tool(&mut self) -> String {
        let mut output = self.close_message();
        output.push_str(&self.close_reasoning());
        output
    }

    fn reasoning(&mut self, delta: &str) -> String {
        let mut output = String::new();
        if self.current_reasoning.is_none() {
            output.push_str(&self.open_reasoning());
        }
        let index = self.current_reasoning.expect("opened above");
        {
            let ItemState::Reasoning(reasoning) = &mut self.items[index] else {
                return output;
            };
            reasoning.text.push_str(delta);
        }
        let ItemState::Reasoning(reasoning) = &mut self.items[index] else {
            return output;
        };
        let item_id = reasoning.id.clone();
        let already_open = reasoning.part_open;
        reasoning.part_open = true;
        if !already_open {
            let mut added = json!({
                "type": "response.content_part.added",
                "item_id": item_id,
                "output_index": index,
                "content_index": 0,
                "part": {"type": "reasoning_text", "text": ""}
            });
            next_sequence(&mut self.sequence, &mut added);
            output.push_str(&event_frame(
                "response.content_part.added",
                &added.to_string(),
            ));
        }
        let mut data = json!({
            "type": "response.reasoning_text.delta",
            "item_id": item_id,
            "output_index": index,
            "content_index": 0,
            "delta": delta
        });
        next_sequence(&mut self.sequence, &mut data);
        output.push_str(&event_frame(
            "response.reasoning_text.delta",
            &data.to_string(),
        ));
        output
    }

    fn message_id(&self, index: usize) -> String {
        match self.items.get(index) {
            Some(ItemState::Message(message)) => message.id.clone(),
            Some(ItemState::Reasoning(reasoning)) => reasoning.id.clone(),
            Some(ItemState::Tool(tool)) => tool.id.clone(),
            None => String::new(),
        }
    }

    fn close_open_items(&mut self, ctx: &mut Ctx<'_>) -> String {
        let mut output = String::new();
        for index in 0..self.items.len() {
            let kind = match &self.items[index] {
                ItemState::Message(message) if !message.done => 0,
                ItemState::Reasoning(reasoning) if !reasoning.done => 1,
                ItemState::Tool(tool) if !tool.done => 2,
                _ => continue,
            };
            match kind {
                0 => {
                    output.push_str(&self.close_part(index));
                    if let Some(ItemState::Message(message)) = self.items.get_mut(index) {
                        message.done = true;
                    }
                    if self.current_message == Some(index) {
                        self.current_message = None;
                    }
                    output.push_str(&self.item_done(index));
                }
                1 => {
                    output.push_str(&self.close_reasoning_part(index));
                    if let Some(ItemState::Reasoning(reasoning)) = self.items.get_mut(index) {
                        reasoning.done = true;
                    }
                    if self.current_reasoning == Some(index) {
                        self.current_reasoning = None;
                    }
                    output.push_str(&self.item_done(index));
                }
                _ => output.push_str(&self.finish_tool(index, ctx)),
            }
        }
        output
    }

    fn finish_tool(&mut self, index: usize, ctx: &mut Ctx<'_>) -> String {
        let Some(ItemState::Tool(tool)) = self.items.get_mut(index) else {
            return String::new();
        };
        if tool.done {
            return String::new();
        }
        // Non-empty arguments are a plain string in both OpenAI protocols; even
        // invalid JSON is preserved verbatim.
        if !tool.custom && tool.arguments.is_empty() {
            if !tool.empty_input {
                ctx.losses.synthesized(
                    &tool.source_path,
                    "empty tool arguments were replaced with an empty object",
                    None,
                );
            }
            tool.arguments = "{}".into();
        }
        tool.done = true;
        let item_id = tool.id.clone();
        let arguments = tool.arguments.clone();
        let custom = tool.custom;
        let mut output = String::new();
        let mut done = if custom {
            json!({
                "type": "response.custom_tool_call_input.done",
                "item_id": item_id,
                "output_index": index,
                "input": arguments
            })
        } else {
            json!({
                "type": "response.function_call_arguments.done",
                "item_id": item_id,
                "output_index": index,
                "arguments": arguments
            })
        };
        next_sequence(&mut self.sequence, &mut done);
        let event = if custom {
            "response.custom_tool_call_input.done"
        } else {
            "response.function_call_arguments.done"
        };
        output.push_str(&event_frame(event, &done.to_string()));
        output.push_str(&self.item_done(index));
        output
    }

    fn final_response(
        &mut self,
        status: &str,
        incomplete_reason: Option<&str>,
        ctx: &mut Ctx<'_>,
    ) -> Value {
        let usage = (!self.usage.is_empty()).then(|| encode_usage(&self.usage, "/usage", ctx));
        let service_tier = if self.service_tier.is_some() {
            self.service_tier.clone()
        } else {
            crate::convert::openai_response_service_tier(
                self.usage.service_tier,
                self.usage.speed,
                crate::Format::OpenAiResponses,
                "/usage/service_tier",
                ctx,
            )
        };
        let output = self
            .items
            .iter()
            .map(|item| item.render(self.incomplete))
            .collect::<Vec<_>>();
        for index in 0..self.items.len() {
            ctx.losses.synthesized(
                format!("/output/{index}/id"),
                "Responses output item id was synthesized",
                None,
            );
        }
        crate::convert::openai_responses::response::report_synthesized_response_defaults(ctx);
        let mut object = response_object(
            &self.id,
            &self.model,
            self.created,
            status,
            incomplete_reason,
            output,
            usage,
            service_tier.as_deref(),
        );
        if let Some(tool_usage) = encode_tool_usage(&self.usage) {
            object["tool_usage"] = tool_usage;
        }
        if let Some(diagnostics) = &self.cache_diagnostics {
            object["prompt_cache_diagnostics"] = encode_cache_diagnostics(diagnostics, ctx);
        }
        if let Some(moderation) = &self.moderation {
            object["moderation"] = moderation.clone();
        }
        object
    }

    fn completed(&mut self, stop: &Option<StopReason>, ctx: &mut Ctx<'_>) -> String {
        let stop_path = self.stop_source_path.clone().unwrap_or_else(|| {
            crate::util::source_path(ctx.from, "stop_reason", "finish_reason", "status").to_owned()
        });
        let has_refusal = self.items.iter().any(|item| {
            matches!(
                item,
                ItemState::Message(message)
                    if message.parts.iter().any(|part| part.kind == PartKind::Refusal)
            )
        });
        let has_tools = self
            .items
            .iter()
            .any(|item| matches!(item, ItemState::Tool(_)));
        let (status, incomplete_reason) =
            encode_status(stop, &stop_path, has_refusal, has_tools, ctx);
        self.incomplete = status == "incomplete";
        let mut output = self.close_open_items(ctx);
        output.push_str(&self.flush_deferred_item_done());
        for (emitted, event) in [
            (
                self.audio_transcript_emitted,
                "response.audio.transcript.done",
            ),
            (self.audio_emitted, "response.audio.done"),
        ] {
            if emitted {
                let mut data = json!({"type": event, "response_id": self.id.clone()});
                next_sequence(&mut self.sequence, &mut data);
                output.push_str(&event_frame(event, &data.to_string()));
            }
        }
        let response = self.final_response(status, incomplete_reason, ctx);
        let (event, kind) = if self.incomplete {
            ("response.incomplete", "response.incomplete")
        } else {
            ("response.completed", "response.completed")
        };
        let mut data = json!({"type": kind, "response": response});
        next_sequence(&mut self.sequence, &mut data);
        output.push_str(&event_frame(event, &data.to_string()));
        output
    }

    /// Terminate a stream that ended without a stop reason. Reporting
    /// `response.completed` would tell the client the response was fully
    /// generated when the upstream actually stopped early.
    fn failed(&mut self, message: &str, ctx: &mut Ctx<'_>) -> String {
        self.incomplete = true;
        let mut output = self.close_open_items(ctx);
        output.push_str(&self.flush_deferred_item_done());
        let mut response = self.final_response("failed", None, ctx);
        if let Some(map) = response.as_object_mut() {
            map.insert(
                "error".into(),
                json!({
                    "code": "server_error",
                    "message": message,
                    "param": null,
                    "type": "api_error"
                }),
            );
        }
        let mut data = json!({"type": "response.failed", "response": response});
        next_sequence(&mut self.sequence, &mut data);
        output.push_str(&event_frame("response.failed", &data.to_string()));
        output
    }
}

/// Streaming state for one Chat tool call while its id/name/arguments arrive in
/// separate chunks.
struct PendingTool {
    item_index: usize,
    call_id: String,
    name: String,
    custom: bool,
    buffered_arguments: String,
    source_path: String,
}

struct ToolChunk {
    tool_index: u64,
    custom: bool,
    call_id: String,
    name: String,
    arguments: String,
    source_path: String,
}

impl PendingTool {
    fn new(custom: bool) -> Self {
        Self {
            item_index: usize::MAX,
            call_id: String::new(),
            name: String::new(),
            custom,
            buffered_arguments: String::new(),
            source_path: String::new(),
        }
    }
}

pub(crate) struct OpenAiToResponses {
    losses: LossCollector,
    emission: ResponsesEmission,
    tools: BTreeMap<u64, PendingTool>,
    stop: Option<StopReason>,
    started: bool,
    stopped: bool,
    reported_fields: std::collections::HashSet<&'static str>,
    choice_index: Option<u64>,
}

impl OpenAiToResponses {
    pub(crate) fn new() -> Self {
        let mut emission = ResponsesEmission::new();
        // The Chat finish reason is only known at the end of the stream; defer
        // output_item.done so its status matches the terminal response status.
        emission.defer_item_done = true;
        Self {
            losses: LossCollector::default(),
            emission,
            tools: BTreeMap::new(),
            stop: None,
            started: false,
            stopped: false,
            reported_fields: std::collections::HashSet::new(),
            choice_index: None,
        }
    }

    fn merge_ctx(&mut self, mut ctx: Ctx<'_>) {
        self.losses.merge(ctx.losses.take());
    }

    fn process_value(&mut self, value: &Value, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        if let Some((error, losses)) = crate::decode_error_any(
            Direction::Output,
            Format::OpenAiChatCompletions,
            Format::OpenAiResponses,
            value,
            ctx.options,
        )? {
            ctx.losses.merge(losses);
            let mut data =
                crate::convert::openai_responses::error::encode_stream_event(&error, ctx);
            next_sequence(&mut self.emission.sequence, &mut data);
            self.stopped = true;
            return Ok(event_frame("error", &data.to_string()));
        }
        let map = as_object(value, "", ctx)?;
        let mut output = String::new();
        if !self.emission.started {
            let id = get_string(map, "id", "", ctx)?.unwrap_or_default();
            let model = get_string(map, "model", "", ctx)?.unwrap_or_default();
            let created = crate::util::get_i64(map, "created", "", ctx)?
                .unwrap_or_else(|| ctx.options.timestamp_now());
            let service_tier = get_string(map, "service_tier", "", ctx)?
                .and_then(|tier| {
                    crate::convert::openai_chat::response::parse_service_tier(
                        &tier,
                        "/service_tier",
                        ctx,
                    )
                })
                .map(|tier| service_tier_to_openai_response(tier, "/service_tier", ctx).to_owned());
            output.push_str(&self.emission.start(&id, &model, created, service_tier));
            self.started = true;
        } else {
            // A Responses object has a single id/model/service_tier; later
            // chunks cannot change them.
            if let Some(id) = get_string(map, "id", "", ctx)?
                && !id.is_empty()
                && id != self.emission.id
                && self.reported_fields.insert("id")
            {
                ctx.losses.approximated(
                    "/id",
                    "the streamed response id changed; the first id was kept",
                    Some(&Value::String(id)),
                );
            }
            if let Some(model) = get_string(map, "model", "", ctx)?
                && !model.is_empty()
                && model != self.emission.model
                && self.reported_fields.insert("model")
            {
                ctx.losses.approximated(
                    "/model",
                    "the streamed response model changed; the first model was kept",
                    Some(&Value::String(model)),
                );
            }
            if let Some(tier) = get_string(map, "service_tier", "", ctx)?
                && let Some(tier) = crate::convert::openai_chat::response::parse_service_tier(
                    &tier,
                    "/service_tier",
                    ctx,
                )
            {
                let mapped = service_tier_to_openai_response(tier, "/service_tier", ctx).to_owned();
                if self.emission.service_tier.as_deref() != Some(mapped.as_str())
                    && self.reported_fields.insert("service_tier")
                {
                    ctx.losses.approximated(
                        "/service_tier",
                        "the streamed service tier changed; the first tier was kept",
                        Some(&Value::String(mapped)),
                    );
                }
            }
        }
        if let Some(usage) = get_object(map, "usage", "", ctx)? {
            self.emission.usage =
                crate::convert::openai_chat::response::decode_usage(usage, "/usage", ctx)?;
        }
        if let Some(value) = map
            .get("system_fingerprint")
            .filter(|value| !value.is_null())
            && self.reported_fields.insert("system_fingerprint")
        {
            ctx.losses.dropped(
                "/system_fingerprint",
                "OpenAI Chat Completions stream field `system_fingerprint` has no Responses representation",
                Some(value),
            );
        }
        if let Some(value) = map.get("moderation").filter(|value| !value.is_null()) {
            self.emission.moderation = Some(crate::convert::moderation::to_responses(
                value,
                "/moderation",
                ctx,
            ));
        }
        if let Some(choices) = get_array(map, "choices", "", ctx)? {
            output.push_str(&self.handle_choices(choices, ctx)?);
        }
        ctx.unknown_fields(
            map,
            &[
                "id",
                "object",
                "created",
                "model",
                "choices",
                "usage",
                "service_tier",
                "system_fingerprint",
                "obfuscation",
                "moderation",
            ],
            "",
        );
        Ok(output)
    }

    fn handle_choices(&mut self, choices: &[Value], ctx: &mut Ctx<'_>) -> Result<String, Error> {
        let mut output = String::new();
        if self.choice_index.is_none() {
            let mut first = None;
            let mut zero = None;
            for (position, choice) in choices.iter().enumerate() {
                let index = choice
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(position as u64);
                first.get_or_insert((index, position));
                if index == 0 {
                    zero = Some((0, position));
                    break;
                }
            }
            if let Some((index, position)) = zero.or(first) {
                self.choice_index = Some(index);
                if index != 0 {
                    ctx.losses.approximated(
                        format!("/choices/{position}/index"),
                        format!("no choice with index 0; used choice with index {index}"),
                        None,
                    );
                }
            }
        }
        for (position, choice) in choices.iter().enumerate() {
            let choice_path = format!("/choices/{position}");
            let choice = as_object(choice, &choice_path, ctx)?;
            let index = get_u64(choice, "index", &choice_path, ctx)?.unwrap_or(position as u64);
            if self.choice_index.is_some_and(|selected| index != selected) {
                ctx.losses.dropped(
                    &choice_path,
                    format!("Responses supports one output; dropped choice with index {index}"),
                    None,
                );
                continue;
            }
            let logprobs_map = get_object(choice, "logprobs", &choice_path, ctx)?;
            if let Some(logprobs) = logprobs_map {
                let logprobs_path = join_path(&choice_path, "logprobs");
                for field in ["refusal", "audio"] {
                    if let Some(value) = logprobs
                        .get(field)
                        .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
                    {
                        ctx.losses.dropped(
                            join_path(&logprobs_path, field),
                            "this logprobs channel has no Responses representation",
                            Some(value),
                        );
                    }
                }
                ctx.unknown_fields(logprobs, &["content", "refusal", "audio"], &logprobs_path);
            }
            let logprobs: Vec<Value> = logprobs_map
                .and_then(|logprobs| logprobs.get("content"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let logprobs_path = join_path(&choice_path, "logprobs/content");
            if let Some(delta) = get_object(choice, "delta", &choice_path, ctx)? {
                output.push_str(&self.process_delta(
                    delta,
                    &join_path(&choice_path, "delta"),
                    &logprobs,
                    &logprobs_path,
                    ctx,
                )?);
            }
            if let Some(reason) = choice.get("finish_reason").filter(|value| !value.is_null()) {
                let reason = crate::convert::openai_chat::response::decode_finish_reason(
                    Some(reason),
                    &join_path(&choice_path, "finish_reason"),
                    ctx,
                )?;
                if self.stop.is_some() && reason.is_some() && self.stop != reason {
                    ctx.losses.approximated(
                        join_path(&choice_path, "finish_reason"),
                        "the streamed finish reason changed; the latest value was kept",
                        None,
                    );
                }
                if reason.is_some() {
                    self.emission.stop_source_path = Some(join_path(&choice_path, "finish_reason"));
                }
                self.stop = reason;
            }
            ctx.unknown_fields(
                choice,
                &["index", "delta", "finish_reason", "logprobs"],
                &choice_path,
            );
        }
        Ok(output)
    }

    fn process_delta(
        &mut self,
        delta: &Map<String, Value>,
        path: &str,
        logprobs: &[Value],
        logprobs_path: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        let mut content_emitted = false;
        if let Some(role) = get_string(delta, "role", path, ctx)?
            && role != "assistant"
        {
            ctx.losses.approximated(
                join_path(path, "role"),
                format!("unexpected streamed role `{role}`; emitted as assistant"),
                None,
            );
        }
        let options = ctx.options;
        if let Some((reasoning, _)) = crate::convert::read_reasoning(delta, options, path, ctx)
            && !reasoning.is_empty()
        {
            if self.emission.current_message.is_some() {
                ctx.losses.reordered(
                    path,
                    "reasoning content arrived after message content; Responses output items cannot preserve the source order",
                );
            }
            output.push_str(&self.emission.reasoning(&reasoning));
        }
        if let Some(content) = get_string(delta, "content", path, ctx)?
            && !content.is_empty()
        {
            content_emitted = true;
            let logprobs =
                crate::convert::logprobs::align_to_text(&content, logprobs, logprobs_path, ctx);
            // Normalize only after alignment: `to_responses` turns a null
            // `bytes` field into an empty array, which would break byte-based
            // alignment by falling back to the token text.
            let logprobs = crate::convert::logprobs::to_responses(&logprobs, logprobs_path, ctx);
            output.push_str(&self.emission.text(&content, PartKind::Text, &logprobs));
        }
        if let Some(refusal) = get_string(delta, "refusal", path, ctx)?
            && !refusal.is_empty()
        {
            output.push_str(&self.emission.text(&refusal, PartKind::Refusal, &[]));
        }
        if let Some(audio) = get_object(delta, "audio", path, ctx)? {
            let audio_path = join_path(path, "audio");
            if let Some(data) = get_string(audio, "data", &audio_path, ctx)?
                && !data.is_empty()
            {
                let mut event = json!({
                    "type": "response.audio.delta",
                    "response_id": self.emission.id.clone(),
                    "delta": data
                });
                next_sequence(&mut self.emission.sequence, &mut event);
                self.emission.audio_emitted = true;
                output.push_str(&event_frame("response.audio.delta", &event.to_string()));
            }
            if let Some(transcript) = get_string(audio, "transcript", &audio_path, ctx)?
                && !transcript.is_empty()
            {
                let mut event = json!({
                    "type": "response.audio.transcript.delta",
                    "response_id": self.emission.id.clone(),
                    "delta": transcript
                });
                next_sequence(&mut self.emission.sequence, &mut event);
                self.emission.audio_transcript_emitted = true;
                output.push_str(&event_frame(
                    "response.audio.transcript.delta",
                    &event.to_string(),
                ));
            }
            for field in ["id", "expires_at"] {
                if let Some(value) = audio.get(field).filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(&audio_path, field),
                        format!("Responses audio stream events have no `{field}` field"),
                        Some(value),
                    );
                }
            }
            ctx.unknown_fields(
                audio,
                &["id", "data", "expires_at", "transcript"],
                &audio_path,
            );
        }
        if let Some(calls) = delta.get("tool_calls").filter(|value| !value.is_null()) {
            output.push_str(&self.tool_calls(calls, &join_path(path, "tool_calls"), false, ctx)?);
        }
        if let Some(function_call) = get_object(delta, "function_call", path, ctx)? {
            let call_path = join_path(path, "function_call");
            let name = get_string(function_call, "name", &call_path, ctx)?.unwrap_or_default();
            let arguments =
                get_string(function_call, "arguments", &call_path, ctx)?.unwrap_or_default();
            ctx.unknown_fields(function_call, &["name", "arguments"], &call_path);
            if !name.is_empty() || !arguments.is_empty() {
                ctx.losses.synthesized(
                    join_path(&call_path, "id"),
                    "legacy streamed function_call has no call id; a synthetic id was emitted",
                    None,
                );
                // Argument fragments are validated only after concatenation at
                // stream end; individual deltas may split a JSON value.
                let calls = json!([{
                    "index": 0,
                    "id": crate::util::synthetic_tool_id("call_legacy", &call_path),
                    "type": "function",
                    "function": {"name": name, "arguments": arguments}
                }]);
                output.push_str(&self.tool_calls(&calls, &call_path, true, ctx)?);
            }
        }
        ctx.unknown_fields_with_thinking(
            delta,
            &[
                "role",
                "content",
                "tool_calls",
                "function_call",
                "refusal",
                "audio",
                "reasoning_content",
                "reasoning",
            ],
            path,
        );
        if !logprobs.is_empty() && !content_emitted {
            ctx.losses.dropped(
                logprobs_path,
                "logprobs do not align with emitted text content; they were dropped",
                Some(&Value::Array(logprobs.to_vec())),
            );
        }
        Ok(output)
    }

    fn parse_tool_chunk(
        &mut self,
        call: &Map<String, Value>,
        call_path: &str,
        fallback_index: u64,
        legacy: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<Option<ToolChunk>, Error> {
        let tool_index = get_u64(call, "index", call_path, ctx)?.unwrap_or(fallback_index);
        let kind = get_string(call, "type", call_path, ctx)?;
        // Streaming deltas normally set `type` only on the chunk that
        // introduces the call. Remember the kind so later chunks (which carry
        // only `function.arguments` or `custom.input`) are read from the right
        // object. If a later chunk disagrees, keep the first kind: the item and
        // its delta events must stay consistent.
        let existing_custom = self.tools.get(&tool_index).map(|entry| entry.custom);
        let custom = match kind.as_deref() {
            Some("function") | Some("custom") => {
                let chunk_custom = kind.as_deref() == Some("custom");
                if let Some(existing) = existing_custom
                    && existing != chunk_custom
                {
                    ctx.losses.approximated(
                        call_path,
                        "streamed tool call type changed; the first type was kept",
                        Some(&Value::Object(call.clone())),
                    );
                    existing
                } else {
                    chunk_custom
                }
            }
            None => existing_custom.unwrap_or_else(|| call.get("custom").is_some()),
            Some(other) => {
                ctx.losses.dropped(
                    call_path,
                    format!("unsupported streamed tool call type `{other}`"),
                    Some(&Value::Object(call.clone())),
                );
                return Ok(None);
            }
        };
        let call_id = get_string(call, "id", call_path, ctx)?.unwrap_or_default();
        let call_id = if call_id.is_empty() {
            call_id
        } else {
            crate::util::sanitize_openai_responses_call_id(
                &call_id,
                &join_path(call_path, "id"),
                ctx,
            )
        };
        let (mut name, arguments) = if custom {
            match get_object(call, "custom", call_path, ctx)? {
                Some(custom) => {
                    let custom_path = join_path(call_path, "custom");
                    let name = get_string(custom, "name", &custom_path, ctx)?.unwrap_or_default();
                    let input = get_string(custom, "input", &custom_path, ctx)?.unwrap_or_default();
                    ctx.unknown_fields(custom, &["name", "input"], &custom_path);
                    (name, input)
                }
                None => (String::new(), String::new()),
            }
        } else {
            match get_object(call, "function", call_path, ctx)? {
                Some(function) => {
                    let function_path = join_path(call_path, "function");
                    let name =
                        get_string(function, "name", &function_path, ctx)?.unwrap_or_default();
                    let arguments =
                        get_string(function, "arguments", &function_path, ctx)?.unwrap_or_default();
                    ctx.unknown_fields(function, &["name", "arguments"], &function_path);
                    (name, arguments)
                }
                None => (String::new(), String::new()),
            }
        };
        if !name.is_empty() {
            let name_path = if legacy {
                join_path(call_path, "name")
            } else {
                join_path(
                    call_path,
                    if custom {
                        "custom/name"
                    } else {
                        "function/name"
                    },
                )
            };
            name = crate::util::sanitize_openai_responses_function_name(&name, &name_path, ctx);
        }
        ctx.unknown_fields(
            call,
            &["index", "id", "type", "function", "custom"],
            call_path,
        );
        Ok(Some(ToolChunk {
            tool_index,
            custom,
            call_id,
            name,
            arguments,
            source_path: call_path.to_owned(),
        }))
    }

    fn tool_calls(
        &mut self,
        value: &Value,
        path: &str,
        legacy: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let calls = crate::util::as_array(value, path, ctx)?;
        let mut output = String::new();
        for (position, call) in calls.iter().enumerate() {
            let call_path = if legacy {
                path.to_owned()
            } else {
                join_path(path, &position.to_string())
            };
            let call = as_object(call, &call_path, ctx)?;
            let Some(chunk) =
                self.parse_tool_chunk(call, &call_path, position as u64, legacy, ctx)?
            else {
                continue;
            };
            let tool_index = chunk.tool_index;
            let custom = chunk.custom;
            let call_id = chunk.call_id;
            let name = chunk.name;
            let arguments = chunk.arguments;
            let source_path = chunk.source_path;
            if let Some(existing) = self
                .tools
                .get(&tool_index)
                .filter(|entry| entry.item_index != usize::MAX)
            {
                if !call_id.is_empty() && existing.call_id != call_id {
                    ctx.losses.approximated(
                        join_path(&call_path, "id"),
                        "streamed tool call id changed after the item was emitted; the first id was kept",
                        None,
                    );
                }
                if !name.is_empty() && existing.name != name {
                    let name_path = if legacy {
                        join_path(&call_path, "name")
                    } else {
                        join_path(
                            &call_path,
                            if custom {
                                "custom/name"
                            } else {
                                "function/name"
                            },
                        )
                    };
                    ctx.losses.approximated(
                        name_path,
                        "streamed tool call name changed after the item was emitted; the first name was kept",
                        None,
                    );
                }
            }
            let entry = self
                .tools
                .entry(tool_index)
                .or_insert_with(|| PendingTool::new(custom));
            if entry.source_path.is_empty() {
                entry.source_path = source_path;
            }
            if entry.item_index == usize::MAX {
                entry.custom = custom;
                // Chat streams may send argument fragments before the chunk
                // that carries `id`/`name`. Buffer them until the call can be
                // opened, otherwise the prefix would be lost silently.
                entry.buffered_arguments.push_str(&arguments);
            }
            if !call_id.is_empty() && entry.item_index == usize::MAX {
                entry.call_id = call_id;
            }
            if !name.is_empty() && entry.item_index == usize::MAX {
                entry.name = name;
            }
            let ready = entry.item_index != usize::MAX
                || (!entry.call_id.is_empty() && !entry.name.is_empty());
            let mut opened = false;
            if ready && entry.item_index == usize::MAX {
                let item_index = self.emission.items.len();
                let item_id = if entry.custom {
                    format!("ctc_{}", self.emission.item_counter)
                } else {
                    format!("fc_{}", self.emission.item_counter)
                };
                self.emission.item_counter += 1;
                output.push_str(&self.emission.open_tool());
                self.emission.items.push(ItemState::Tool(ToolState {
                    id: item_id,
                    call_id: entry.call_id.clone(),
                    name: entry.name.clone(),
                    arguments: String::new(),
                    custom: entry.custom,
                    source_path: if legacy {
                        join_path(&call_path, "arguments")
                    } else {
                        join_path(
                            &call_path,
                            if entry.custom {
                                "custom/input"
                            } else {
                                "function/arguments"
                            },
                        )
                    },
                    empty_input: false,
                    caller: None,
                    done: false,
                }));
                entry.item_index = item_index;
                opened = true;
                output.push_str(&self.emission.item_added(item_index));
            }
            let item_index = entry.item_index;
            if item_index == usize::MAX {
                continue;
            }
            let payload = if opened {
                std::mem::take(&mut entry.buffered_arguments)
            } else {
                String::new()
            };
            if opened && let Some(ItemState::Tool(tool)) = self.emission.items.get_mut(item_index) {
                tool.arguments = payload.clone();
            }
            let payload = if opened { payload } else { arguments };
            if payload.is_empty() {
                continue;
            }
            let item_id = self.emission.message_id(item_index);
            if !opened && let Some(ItemState::Tool(tool)) = self.emission.items.get_mut(item_index)
            {
                tool.arguments.push_str(&payload);
            }
            let mut data = if custom {
                json!({
                    "type": "response.custom_tool_call_input.delta",
                    "item_id": item_id,
                    "output_index": item_index,
                    "delta": payload
                })
            } else {
                json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": item_id,
                    "output_index": item_index,
                    "delta": payload
                })
            };
            next_sequence(&mut self.emission.sequence, &mut data);
            let event = if custom {
                "response.custom_tool_call_input.delta"
            } else {
                "response.function_call_arguments.delta"
            };
            output.push_str(&event_frame(event, &data.to_string()));
        }
        Ok(output)
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        if !self.emission.started {
            return Err(Error::InvalidSse(
                "OpenAI stream ended before a response could be created".into(),
            ));
        }
        for (tool_index, entry) in &self.tools {
            if entry.item_index == usize::MAX {
                let path = if entry.source_path.is_empty() {
                    format!("/choices/0/delta/tool_calls/{tool_index}")
                } else {
                    entry.source_path.clone()
                };
                ctx.losses.dropped(
                    path,
                    "tool call never received both an id and a name; it was dropped",
                    None,
                );
            }
        }
        let Some(stop) = self.stop.clone() else {
            ctx.losses.synthesized(
                "/finish_reason",
                "OpenAI stream ended without a finish reason; the response was marked failed",
                None,
            );
            return Ok(self
                .emission
                .failed("OpenAI stream ended without a finish reason", ctx));
        };
        Ok(self.emission.completed(&Some(stop), ctx))
    }
}

impl SseTranscoder for OpenAiToResponses {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if event.data.trim() == "[DONE]" {
            let mut ctx = Ctx::new(
                Direction::Output,
                Format::OpenAiChatCompletions,
                Format::OpenAiResponses,
                options,
            );
            let result = self.finish_stream(&mut ctx);
            self.merge_ctx(ctx);
            let output = result?;
            self.stopped = true;
            return Ok(output);
        }
        let value: Value = match serde_json::from_str(&event.data) {
            Ok(value) => value,
            Err(source) => {
                return Err(Error::Json {
                    direction: Direction::Output,
                    format: Format::OpenAiChatCompletions,
                    source,
                });
            }
        };
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiChatCompletions,
            Format::OpenAiResponses,
            options,
        );
        let obfuscation = match value.get("obfuscation").filter(|value| !value.is_null()) {
            Some(Value::String(value)) => Some(Value::String(value.clone())),
            Some(other) => {
                ctx.losses.invalid(
                    "/obfuscation",
                    "stream obfuscation must be a string; it was dropped",
                    Some(other),
                );
                None
            }
            None => None,
        };
        let result = self.process_value(&value, &mut ctx);
        self.merge_ctx(ctx);
        result.map(|output| match obfuscation {
            Some(obfuscation) => crate::sse::attach_obfuscation(output, &obfuscation),
            None => output,
        })
    }

    fn finish(&mut self, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiChatCompletions,
            Format::OpenAiResponses,
            options,
        );
        let result = self.finish_stream(&mut ctx);
        self.merge_ctx(ctx);
        let output = result?;
        self.stopped = true;
        Ok(output)
    }

    fn losses(&self) -> &[Loss] {
        self.losses.as_slice()
    }

    fn take_losses(&mut self) -> Vec<Loss> {
        self.losses.take()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Text,
    Thinking,
    Tool,
    Other,
}

pub(crate) struct AnthropicToResponses {
    losses: LossCollector,
    emission: ResponsesEmission,
    tools: BTreeMap<u64, usize>,
    /// Whether a tool_use block arrived with non-empty prefilled input.
    tool_prefilled: BTreeMap<u64, bool>,
    blocks: BTreeMap<u64, BlockKind>,
    stop: Option<StopReason>,
    started: bool,
    stopped: bool,
    pending_signature: Option<String>,
    pending_signature_path: Option<String>,
}

impl AnthropicToResponses {
    pub(crate) fn new() -> Self {
        let mut emission = ResponsesEmission::new();
        emission.defer_item_done = true;
        Self {
            losses: LossCollector::default(),
            emission,
            tools: BTreeMap::new(),
            tool_prefilled: BTreeMap::new(),
            blocks: BTreeMap::new(),
            stop: None,
            started: false,
            stopped: false,
            pending_signature: None,
            pending_signature_path: None,
        }
    }

    fn merge_ctx(&mut self, mut ctx: Ctx<'_>) {
        self.losses.merge(ctx.losses.take());
    }

    fn process_value(
        &mut self,
        event_name: Option<&str>,
        value: &Value,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if let Some((error, losses)) = crate::decode_error_any(
            Direction::Output,
            Format::AnthropicMessages,
            Format::OpenAiResponses,
            value,
            ctx.options,
        )? {
            ctx.losses.merge(losses);
            let mut data =
                crate::convert::openai_responses::error::encode_stream_event(&error, ctx);
            next_sequence(&mut self.emission.sequence, &mut data);
            self.stopped = true;
            return Ok(event_frame("error", &data.to_string()));
        }
        let map = as_object(value, "", ctx)?;
        let kind = match map.get("type") {
            Some(Value::String(kind)) => kind.as_str(),
            Some(Value::Null) | None => {
                event_name.ok_or_else(|| ctx.invalid("", "Anthropic stream event has no type"))?
            }
            Some(other) => {
                return Err(ctx.invalid(
                    "/type",
                    format!("expected string, found {}", crate::util::type_name(other)),
                ));
            }
        };
        match kind {
            "message_start" => self.handle_message_start(map, ctx),
            "content_block_start" => self.handle_block_start(map, ctx),
            "content_block_delta" => self.handle_block_delta(map, ctx),
            "content_block_stop" => self.handle_block_stop(map, ctx),
            "message_delta" => self.handle_message_delta(map, ctx),
            "message_stop" => {
                ctx.unknown_fields(map, &["type"], "");
                self.handle_message_stop(ctx)
            }
            "ping" => {
                ctx.unknown_fields(map, &["type"], "");
                Ok(String::new())
            }
            "error" => {
                let error = crate::convert::anthropic_messages::error::decode(value, ctx)?;
                if error.request_id.is_some() {
                    ctx.losses.dropped(
                        "/request_id",
                        "Responses error events have no request_id field",
                        None,
                    );
                }
                let type_path = if error.type_source_path.is_empty() {
                    "/error/type"
                } else {
                    &error.type_source_path
                };
                let code = crate::convert::error_type_to_openai(&error.kind, type_path, ctx);
                let mut data = json!({
                    "type": "error",
                    "code": code,
                    "message": error.message,
                    "param": Value::Null
                });
                next_sequence(&mut self.emission.sequence, &mut data);
                self.stopped = true;
                Ok(event_frame("error", &data.to_string()))
            }
            other => {
                ctx.losses.dropped(
                    "/events",
                    format!("unknown Anthropic stream event `{other}`"),
                    Some(value),
                );
                Ok(String::new())
            }
        }
    }

    fn handle_message_start(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.started {
            return Ok(String::new());
        }
        let message = get_object(map, "message", "", ctx)?
            .ok_or_else(|| ctx.invalid("/message", "message_start is missing `message`"))?;
        crate::convert::anthropic_messages::stream::report_ignored_message_start_fields(
            message, ctx,
        );
        ctx.unknown_fields(map, &["type", "message"], "");
        let id = required_string(message, "id", "/message", ctx)?;
        let model = required_string(message, "model", "/message", ctx)?;
        let created = ctx.options.timestamp_now();
        ctx.losses.synthesized(
            "/created_at",
            "Anthropic messages have no creation timestamp; a value was synthesized",
            None,
        );
        if let Some(usage) = get_object(message, "usage", "/message", ctx)? {
            self.emission.usage = crate::convert::anthropic_messages::response::decode_usage(
                usage,
                "/message/usage",
                ctx,
            )?;
        }
        self.emission.cache_diagnostics =
            crate::convert::anthropic_messages::response::decode_cache_diagnostics(
                message, "/message", ctx,
            )?;
        self.started = true;
        Ok(self.emission.start(&id, &model, created, None))
    }

    fn handle_block_start(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let index = get_u64(map, "index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/index", "content_block_start is missing `index`"))?;
        let block = get_object(map, "content_block", "", ctx)?
            .ok_or_else(|| ctx.invalid("/content_block", "missing content block"))?;
        let kind = required_string(block, "type", "/content_block", ctx)?;
        let block_kind = match kind.as_str() {
            "text" => BlockKind::Text,
            "thinking" | "redacted_thinking" => BlockKind::Thinking,
            "tool_use" => BlockKind::Tool,
            _ => BlockKind::Other,
        };
        ctx.unknown_fields(map, &["type", "index", "content_block"], "");
        let block_known: &[&str] = match kind.as_str() {
            "text" => &["type", "text", "cache_control", "citations"],
            "thinking" => &["type", "thinking", "signature", "cache_control"],
            "redacted_thinking" => &["type", "data"],
            "tool_use" => &[
                "type",
                "id",
                "name",
                "input",
                "cache_control",
                "caller",
                "toolset_name",
            ],
            _ => &[],
        };
        if !block_known.is_empty() {
            ctx.unknown_fields(block, block_known, "/content_block");
        }
        self.blocks.insert(index, block_kind);
        let mut output = String::new();
        if block
            .get("cache_control")
            .is_some_and(|value| !value.is_null())
        {
            ctx.losses.dropped(
                "/content_block/cache_control",
                "Responses output content cannot carry a cache breakpoint",
                block.get("cache_control"),
            );
        }
        if block
            .get("citations")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
        {
            ctx.losses.dropped(
                "/content_block/citations",
                "Responses output text has no Anthropic citation objects",
                block.get("citations"),
            );
        }
        match kind.as_str() {
            "text" => output.push_str(&self.handle_block_text(block, ctx)?),
            "thinking" => output.push_str(&self.handle_block_thinking(block, ctx)?),
            "redacted_thinking" => {
                output.push_str(&self.handle_block_redacted(block, ctx)?);
            }
            "tool_use" => {
                output.push_str(&self.handle_block_tool(index, block, ctx)?);
            }
            other => {
                ctx.losses.dropped(
                    "/content_block",
                    format!("Anthropic `{other}` content block has no Responses representation"),
                    Some(&Value::Object(block.clone())),
                );
            }
        }
        Ok(output)
    }

    fn handle_block_text(
        &mut self,
        block: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        if let Some(text) = get_string(block, "text", "/content_block", ctx)?
            && !text.is_empty()
        {
            output.push_str(&self.emission.text(&text, PartKind::Text, &[]));
        }
        Ok(output)
    }

    fn handle_block_thinking(
        &mut self,
        block: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = self.emission.open_reasoning();
        if let Some(text) = get_string(block, "thinking", "/content_block", ctx)?
            && !text.is_empty()
        {
            output.push_str(&self.emission.reasoning(&text));
        }
        self.pending_signature = get_string(block, "signature", "/content_block", ctx)?;
        self.pending_signature_path = self
            .pending_signature
            .as_ref()
            .map(|_| "/content_block/signature".to_owned());
        Ok(output)
    }

    fn handle_block_redacted(
        &mut self,
        block: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        ctx.losses.approximated(
            "/content_block",
            "Anthropic redacted_thinking was represented as a Responses reasoning item; the block type cannot be distinguished from encrypted reasoning",
            None,
        );
        let data = required_string(block, "data", "/content_block", ctx)?;
        let mut output = self.emission.open_reasoning();
        if let Some(index) = self.emission.current_reasoning
            && let Some(ItemState::Reasoning(reasoning)) = self.emission.items.get_mut(index)
        {
            reasoning.encrypted = Some(data);
        }
        output.push_str(&self.emission.close_reasoning());
        Ok(output)
    }

    fn handle_block_tool(
        &mut self,
        index: u64,
        block: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if let Some(value) = block.get("toolset_name").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                "/content_block/toolset_name",
                "Responses tool calls have no `toolset_name` field",
                Some(value),
            );
        }
        let caller = match block.get("caller").filter(|value| !value.is_null()) {
            Some(value @ Value::Object(object))
                if object.get("type").and_then(Value::as_str) == Some("direct") =>
            {
                Some(value.clone())
            }
            Some(value) => {
                ctx.losses.dropped(
                    "/content_block/caller",
                    "only direct tool callers are shared by the Responses API",
                    Some(value),
                );
                None
            }
            None => None,
        };
        let id = required_string(block, "id", "/content_block", ctx)?;
        let name = required_string(block, "name", "/content_block", ctx)?;
        let name =
            crate::util::sanitize_openai_responses_function_name(&name, "/content_block/name", ctx);
        let mut empty_input = false;
        let arguments = match block.get("input") {
            None | Some(Value::Null) => String::new(),
            Some(Value::Object(map)) if map.is_empty() => {
                empty_input = true;
                String::new()
            }
            Some(input @ Value::Object(_)) => serde_json::to_string(input).unwrap_or_default(),
            Some(input) => {
                ctx.losses.invalid(
                    "/content_block/input",
                    "Anthropic tool_use input must be an object; it was replaced with an empty object",
                    Some(input),
                );
                "{}".to_owned()
            }
        };
        let item_index = self.emission.items.len();
        let item_id = format!("fc_{}", self.emission.item_counter);
        self.emission.item_counter += 1;
        let prefilled = !arguments.is_empty();
        self.tool_prefilled.insert(index, prefilled);
        let mut output = self.emission.open_tool();
        let call_id = crate::util::sanitize_openai_responses_call_id(&id, "/content_block/id", ctx);
        self.emission.items.push(ItemState::Tool(ToolState {
            id: item_id,
            call_id,
            name,
            arguments,
            custom: false,
            source_path: "/content_block".into(),
            caller,
            empty_input,
            done: false,
        }));
        self.tools.insert(index, item_index);
        output.push_str(&self.emission.item_added(item_index));
        if prefilled {
            let arguments = match &self.emission.items[item_index] {
                ItemState::Tool(tool) => tool.arguments.as_str(),
                _ => "",
            };
            let mut data = json!({
                "type": "response.function_call_arguments.delta",
                "item_id": self.emission.message_id(item_index),
                "output_index": item_index,
                "delta": arguments
            });
            next_sequence(&mut self.emission.sequence, &mut data);
            output.push_str(&event_frame(
                "response.function_call_arguments.delta",
                &data.to_string(),
            ));
        }
        Ok(output)
    }

    fn handle_block_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let index = get_u64(map, "index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/index", "content_block_delta is missing `index`"))?;
        let delta = get_object(map, "delta", "", ctx)?
            .ok_or_else(|| ctx.invalid("/delta", "content_block_delta is missing `delta`"))?;
        let kind = required_string(delta, "type", "/delta", ctx)?;
        ctx.unknown_fields(map, &["type", "index", "delta"], "");
        let delta_known: &[&str] = match kind.as_str() {
            "text_delta" => &["type", "text"],
            "thinking_delta" => &["type", "thinking"],
            "signature_delta" => &["type", "signature"],
            "input_json_delta" => &["type", "partial_json"],
            "citations_delta" => &["type", "citation"],
            _ => &[],
        };
        if !delta_known.is_empty() {
            ctx.unknown_fields(delta, delta_known, "/delta");
        }
        let output = match kind.as_str() {
            "text_delta" => {
                let text = required_string(delta, "text", "/delta", ctx)?;
                self.emission.text(&text, PartKind::Text, &[])
            }
            "thinking_delta" => {
                let text = required_string(delta, "thinking", "/delta", ctx)?;
                self.emission.reasoning(&text)
            }
            "signature_delta" => {
                self.pending_signature = get_string(delta, "signature", "/delta", ctx)?;
                self.pending_signature_path = self
                    .pending_signature
                    .as_ref()
                    .map(|_| "/delta/signature".to_owned());
                String::new()
            }
            "input_json_delta" => {
                let partial = required_string(delta, "partial_json", "/delta", ctx)?;
                let Some(item_index) = self.tools.get(&index).copied() else {
                    ctx.losses.dropped(
                        "/delta/partial_json",
                        "tool input delta had no matching tool_use block",
                        None,
                    );
                    return Ok(String::new());
                };
                let prefilled = self.tool_prefilled.get(&index).copied().unwrap_or(false);
                if prefilled {
                    ctx.losses.dropped(
                        "/delta/partial_json",
                        "tool input was already present on content_block_start; the delta was ignored",
                        None,
                    );
                    return Ok(String::new());
                }
                if let Some(ItemState::Tool(tool)) = self.emission.items.get_mut(item_index) {
                    tool.arguments.push_str(&partial);
                    tool.source_path = "/delta/partial_json".into();
                }
                let item_id = self.emission.message_id(item_index);
                let mut data = json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": item_id,
                    "output_index": item_index,
                    "delta": partial
                });
                next_sequence(&mut self.emission.sequence, &mut data);
                event_frame("response.function_call_arguments.delta", &data.to_string())
            }
            "citations_delta" => {
                ctx.losses.dropped(
                    "/delta/citation",
                    "Responses output text has no Anthropic citation objects",
                    delta.get("citation"),
                );
                String::new()
            }
            other => {
                ctx.losses.dropped(
                    "/delta",
                    format!("unknown Anthropic content block delta `{other}`"),
                    Some(&Value::Object(delta.clone())),
                );
                String::new()
            }
        };
        Ok(output)
    }

    fn handle_block_stop(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let index = get_u64(map, "index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/index", "content_block_stop is missing `index`"))?;
        ctx.unknown_fields(map, &["type", "index"], "");
        let mut output = String::new();
        match self.blocks.remove(&index) {
            Some(BlockKind::Text) => output.push_str(&self.emission.close_message_part()),
            Some(BlockKind::Thinking) => {
                let signature = self.pending_signature.take();
                let signature_path = self.pending_signature_path.take();
                if let Some(reasoning_index) = self.emission.current_reasoning
                    && let Some(ItemState::Reasoning(reasoning)) =
                        self.emission.items.get_mut(reasoning_index)
                    && let Some(signature) = signature
                    && !signature.is_empty()
                {
                    ctx.losses.approximated(
                        signature_path.as_deref().unwrap_or("/delta/signature"),
                        "provider-scoped Anthropic thinking signatures are copied as OpenAI encrypted_content; the target provider may reject them",
                        Some(&Value::String(signature.clone())),
                    );
                    reasoning.encrypted = Some(signature);
                }
                output.push_str(&self.emission.close_reasoning());
            }
            Some(BlockKind::Tool) => {
                self.tool_prefilled.remove(&index);
                if let Some(item_index) = self.tools.get(&index).copied() {
                    output.push_str(&self.emission.finish_tool(item_index, ctx));
                }
            }
            Some(BlockKind::Other) | None => {}
        }
        Ok(output)
    }

    fn handle_message_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let delta = get_object(map, "delta", "", ctx)?
            .ok_or_else(|| ctx.invalid("/delta", "message_delta is missing `delta`"))?;
        ctx.unknown_fields(map, &["type", "delta", "usage"], "");
        crate::convert::anthropic_messages::stream::report_ignored_message_delta_fields(delta, ctx);
        if let Some(reason) = get_string(delta, "stop_reason", "/delta", ctx)? {
            self.emission.stop_source_path = Some("/delta/stop_reason".into());
            self.stop = Some(
                crate::convert::anthropic_messages::response::parse_stop_reason(
                    &reason,
                    "/delta/stop_reason",
                    ctx,
                ),
            );
        }
        if let Some(sequence) = get_string(delta, "stop_sequence", "/delta", ctx)? {
            ctx.losses.dropped(
                "/delta/stop_sequence",
                "Responses have no matched stop-sequence field",
                Some(&Value::String(sequence)),
            );
        }
        if let Some(usage) = get_object(map, "usage", "", ctx)? {
            if let Some(tier) = get_string(usage, "service_tier", "/usage", ctx)? {
                self.emission.usage.service_tier =
                    crate::convert::anthropic_messages::response::parse_service_tier(
                        &tier,
                        "/usage/service_tier",
                        ctx,
                    );
            }
            if let Some(speed) = get_string(usage, "speed", "/usage", ctx)? {
                self.emission.usage.speed = match speed.as_str() {
                    "standard" => Some(crate::ir::Speed::Standard),
                    "fast" => Some(crate::ir::Speed::Fast),
                    other => {
                        ctx.losses.dropped(
                            "/usage/speed",
                            format!("unknown Anthropic usage speed `{other}`"),
                            None,
                        );
                        None
                    }
                };
            }
            if let Some(value) = get_u64(usage, "input_tokens", "/usage", ctx)? {
                self.emission.usage.input_tokens = Some(value);
            }
            if let Some(value) = get_u64(usage, "output_tokens", "/usage", ctx)? {
                self.emission.usage.output_tokens = Some(value);
            }
            if let Some(value) = get_u64(usage, "cache_read_input_tokens", "/usage", ctx)? {
                self.emission.usage.cache_read_tokens = Some(value);
            }
            if let Some(value) = get_u64(usage, "cache_creation_input_tokens", "/usage", ctx)? {
                self.emission.usage.cache_write_tokens = Some(value);
            }
            if let Some(details) = get_object(usage, "output_tokens_details", "/usage", ctx)? {
                let details_path = "/usage/output_tokens_details";
                self.emission.usage.reasoning_tokens =
                    get_u64(details, "thinking_tokens", details_path, ctx)?;
                ctx.unknown_fields(details, &["thinking_tokens"], details_path);
            }
            if let Some(tool_use) = get_object(usage, "server_tool_use", "/usage", ctx)? {
                let tool_path = "/usage/server_tool_use";
                self.emission.usage.web_search_requests =
                    get_u64(tool_use, "web_search_requests", tool_path, ctx)?;
                self.emission.usage.web_fetch_requests =
                    get_u64(tool_use, "web_fetch_requests", tool_path, ctx)?;
                ctx.unknown_fields(
                    tool_use,
                    &["web_search_requests", "web_fetch_requests"],
                    tool_path,
                );
            }
            crate::convert::anthropic_messages::stream::report_ignored_delta_usage_fields(
                usage, "/usage", ctx,
            );
        }
        Ok(String::new())
    }

    fn handle_message_stop(&mut self, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        self.require_started(ctx)?;
        if self.stopped {
            return Ok(String::new());
        }
        let stop = if self.stop.is_none() {
            ctx.losses.synthesized(
                "/delta/stop_reason",
                "Anthropic stream ended without a stop reason; `end_turn` was synthesized",
                None,
            );
            Some(StopReason::EndTurn)
        } else {
            self.stop.clone()
        };
        let output = self.emission.completed(&stop, ctx);
        self.stopped = true;
        Ok(output)
    }

    fn require_started(&self, ctx: &Ctx<'_>) -> Result<(), Error> {
        if self.started {
            Ok(())
        } else {
            Err(ctx.invalid("", "Anthropic stream event arrived before message_start"))
        }
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if !self.started {
            return Err(Error::InvalidSse(
                "Anthropic stream ended before message_start".into(),
            ));
        }
        ctx.losses.synthesized(
            "/message_stop",
            "Anthropic stream ended without message_stop; the response was terminated",
            None,
        );
        let Some(stop) = self.stop.clone() else {
            ctx.losses.synthesized(
                "/delta/stop_reason",
                "Anthropic stream ended without a stop reason; the response was marked failed",
                None,
            );
            return Ok(self
                .emission
                .failed("Anthropic stream ended without a stop reason", ctx));
        };
        Ok(self.emission.completed(&Some(stop), ctx))
    }
}

impl SseTranscoder for AnthropicToResponses {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        let value: Value = match serde_json::from_str(&event.data) {
            Ok(value) => value,
            Err(source) => {
                return Err(Error::Json {
                    direction: Direction::Output,
                    format: Format::AnthropicMessages,
                    source,
                });
            }
        };
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::AnthropicMessages,
            Format::OpenAiResponses,
            options,
        );
        let result = self.process_value(event.event.as_deref(), &value, &mut ctx);
        self.merge_ctx(ctx);
        result
    }

    fn finish(&mut self, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::AnthropicMessages,
            Format::OpenAiResponses,
            options,
        );
        let result = self.finish_stream(&mut ctx);
        self.merge_ctx(ctx);
        result
    }

    fn losses(&self) -> &[Loss] {
        self.losses.as_slice()
    }

    fn take_losses(&mut self) -> Vec<Loss> {
        self.losses.take()
    }
}
