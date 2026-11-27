use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    ConversionOptions, Direction, Error, Format, Loss,
    convert::{SseTranscoder, read_reasoning, stop_to_anthropic},
    ir::{ServiceTier, StopReason, Usage},
    loss::LossCollector,
    sse::{SseEvent, event_frame},
    util::{Ctx, as_array, as_object, get_array, get_i64, get_object, get_string, join_path},
};

use super::response::{decode_finish_reason, decode_usage, parse_service_tier};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveBlock {
    Thinking,
    Text,
}

#[derive(Debug, Default)]
struct ToolCallBuffer {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
    custom: bool,
    dropped: bool,
    /// Whether the call came from the legacy flat `function_call` delta field.
    legacy: bool,
    /// Position of this tool call in the first chunk that mentioned it.
    array_position: Option<usize>,
    /// Position of the chunk that supplied the id.
    id_position: Option<usize>,
    /// Position of the first chunk that supplied function arguments.
    arguments_position: Option<usize>,
}

pub(crate) struct OpenAiToAnthropic {
    losses: LossCollector,
    started: bool,
    stopped: bool,
    tools_flushed: bool,
    message_id: String,
    model: String,
    block_index: u64,
    active: Option<ActiveBlock>,
    tool_calls: BTreeMap<u64, ToolCallBuffer>,
    tools_seen: bool,
    /// Whether at least one `tool_use` content block was emitted.
    emitted_tool_use: bool,
    /// Tool ids already emitted in the target stream.
    emitted_tool_ids: std::collections::HashSet<String>,
    stop: Option<StopReason>,
    usage: Usage,
    service_tier: Option<ServiceTier>,
    reported_stream_fields: u8,
    choice_index: Option<u64>,
}

impl OpenAiToAnthropic {
    pub(crate) fn new() -> Self {
        Self {
            losses: LossCollector::default(),
            started: false,
            stopped: false,
            tools_flushed: false,
            message_id: String::new(),
            model: String::new(),
            block_index: 0,
            active: None,
            tool_calls: BTreeMap::new(),
            tools_seen: false,
            emitted_tool_use: false,
            emitted_tool_ids: std::collections::HashSet::new(),
            stop: None,
            usage: Usage::default(),
            service_tier: None,
            reported_stream_fields: 0,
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
            Format::AnthropicMessages,
            value,
            ctx.options,
        )? {
            ctx.losses.merge(losses);
            let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(event_frame("error", &rendered.to_string()));
        }
        let map = as_object(value, "", ctx)?;
        let id = match map.get("id") {
            Some(Value::String(id)) => id.as_str(),
            Some(Value::Null) | None => {
                return Err(ctx.invalid("/id", "missing required string"));
            }
            Some(other) => {
                return Err(ctx.invalid(
                    "/id",
                    format!("expected string, found {}", crate::util::type_name(other)),
                ));
            }
        };
        let model = match map.get("model") {
            Some(Value::String(model)) => model.as_str(),
            Some(Value::Null) | None => {
                return Err(ctx.invalid("/model", "missing required string"));
            }
            Some(other) => {
                return Err(ctx.invalid(
                    "/model",
                    format!("expected string, found {}", crate::util::type_name(other)),
                ));
            }
        };
        let created = get_i64(map, "created", "", ctx)?.unwrap_or(0);
        let mut output = String::new();

        if let Some(tier) = get_string(map, "service_tier", "", ctx)? {
            let tier = parse_service_tier(&tier, "/service_tier", ctx);
            if self.started {
                if tier.is_some() && tier != self.service_tier {
                    ctx.losses.dropped(
                        "/service_tier",
                        "OpenAI service tier changed after message_start and cannot be represented",
                        map.get("service_tier"),
                    );
                }
            } else {
                self.service_tier = tier;
            }
        }
        if !self.started {
            self.message_id = id.to_owned();
            self.model = model.to_owned();
            self.started = true;
            ctx.losses.dropped(
                "/created",
                "Anthropic stream messages have no creation timestamp",
                None,
            );
            output.push_str(&self.emit_message_start(created, ctx));
        } else if (id != self.message_id || model != self.model) && !self.message_id.is_empty() {
            ctx.losses.approximated(
                "/model",
                "the source stream changed id/model mid-stream; the first values were kept",
                None,
            );
        }

        for (bit, field) in ["obfuscation", "moderation", "system_fingerprint"]
            .into_iter()
            .enumerate()
        {
            let Some(value) = map.get(field).filter(|value| !value.is_null()) else {
                continue;
            };
            let mask = 1u8 << bit;
            if self.reported_stream_fields & mask != 0 {
                continue;
            }
            self.reported_stream_fields |= mask;
            ctx.losses.dropped(
                join_path("", field),
                format!("OpenAI stream field `{field}` has no Anthropic representation"),
                Some(value),
            );
        }
        if let Some(usage) = get_object(map, "usage", "", ctx)? {
            self.usage = decode_usage(usage, "/usage", ctx)?;
        }
        if let Some(choices) = get_array(map, "choices", "", ctx)? {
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
                let index = crate::util::get_u64(choice, "index", &choice_path, ctx)?
                    .unwrap_or(position as u64);
                if self.choice_index.is_some_and(|selected| index != selected) {
                    ctx.losses.dropped(
                        &choice_path,
                        format!("Anthropic Messages supports one choice; dropped choice with index {index}"),
                        None,
                    );
                    continue;
                }
                if let Some(logprobs) = choice.get("logprobs").filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(&choice_path, "logprobs"),
                        "Anthropic Messages has no logprobs",
                        Some(logprobs),
                    );
                }
                if let Some(delta) = get_object(choice, "delta", &choice_path, ctx)? {
                    output.push_str(&self.process_delta(
                        delta,
                        &join_path(&choice_path, "delta"),
                        ctx,
                    )?);
                }
                if let Some(reason) = choice.get("finish_reason").filter(|value| !value.is_null()) {
                    let reason = decode_finish_reason(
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
                    self.stop = reason;
                    output.push_str(&self.flush_tools(ctx));
                }
                ctx.unknown_fields(
                    choice,
                    &["index", "delta", "finish_reason", "logprobs"],
                    &choice_path,
                );
            }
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

    fn process_delta(
        &mut self,
        delta: &Map<String, Value>,
        path: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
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
        if let Some((reasoning, _field)) = read_reasoning(delta, options, path, ctx)
            && !reasoning.is_empty()
        {
            if self.tools_seen {
                ctx.losses.reordered(
                    path,
                    "reasoning emitted after a tool call was reordered before the tool_use block",
                );
            }
            output.push_str(&self.ensure_block(ActiveBlock::Thinking, ctx));
            output.push_str(&event_frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": self.block_index - 1,
                    "delta": {"type": "thinking_delta", "thinking": reasoning}
                })
                .to_string(),
            ));
        }
        if let Some(content) = get_string(delta, "content", path, ctx)?
            && !content.is_empty()
        {
            if self.tools_seen {
                ctx.losses.reordered(
                    path,
                    "content emitted after a tool call was reordered before the tool_use block",
                );
            }
            output.push_str(&self.ensure_block(ActiveBlock::Text, ctx));
            output.push_str(&event_frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": self.block_index - 1,
                    "delta": {"type": "text_delta", "text": content}
                })
                .to_string(),
            ));
        }
        if let Some(refusal) = get_string(delta, "refusal", path, ctx)?
            && !refusal.is_empty()
        {
            if self.tools_seen {
                ctx.losses.reordered(
                    path,
                    "refusal emitted after a tool call was reordered before the tool_use block",
                );
            }
            ctx.losses.approximated(
                join_path(path, "refusal"),
                "OpenAI refusal deltas are streamed as Anthropic text",
                None,
            );
            output.push_str(&self.ensure_block(ActiveBlock::Text, ctx));
            output.push_str(&event_frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": self.block_index - 1,
                    "delta": {"type": "text_delta", "text": refusal}
                })
                .to_string(),
            ));
        }
        if let Some(calls) = delta.get("tool_calls").filter(|value| !value.is_null()) {
            self.buffer_tool_calls(calls, &join_path(path, "tool_calls"), ctx)?;
        }
        if let Some(call) = delta.get("function_call").filter(|value| !value.is_null()) {
            // Legacy `function_call` deltas have no index/id. Anthropic can
            // represent them as a tool_use block, so buffer them like a normal
            // call with a deterministic synthetic id.
            let call_path = join_path(path, "function_call");
            let call = as_object(call, &call_path, ctx)?;
            let buffer = self.tool_calls.entry(u64::MAX).or_default();
            buffer.legacy = true;
            buffer.array_position.get_or_insert(0);
            if buffer.id.is_none() {
                buffer.id = Some(crate::util::synthetic_tool_id(
                    "call_legacy_stream",
                    &call_path,
                ));
                ctx.losses.synthesized(
                    join_path(&call_path, "id"),
                    "legacy OpenAI `function_call` has no call id; a deterministic synthetic id was generated",
                    None,
                );
            }
            if let Some(name) = get_string(call, "name", &call_path, ctx)? {
                buffer.name = Some(name);
            }
            if let Some(arguments) = get_string(call, "arguments", &call_path, ctx)? {
                buffer.arguments_position.get_or_insert(0);
                buffer.arguments.push_str(&arguments);
            }
            ctx.unknown_fields(call, &["name", "arguments"], &call_path);
            self.tools_seen = true;
        }
        if let Some(audio) = delta.get("audio").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, "audio"),
                "Anthropic Messages has no audio output block",
                Some(audio),
            );
        }
        let known = [
            "role",
            "content",
            "tool_calls",
            "function_call",
            "refusal",
            "audio",
            "reasoning_content",
            "reasoning",
        ];
        ctx.unknown_fields_with_thinking(delta, &known, path);
        Ok(output)
    }

    fn buffer_tool_calls(
        &mut self,
        value: &Value,
        path: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), Error> {
        let calls = as_array(value, path, ctx)?;
        if !calls.is_empty() {
            self.tools_seen = true;
        }
        for (position, call) in calls.iter().enumerate() {
            let call_path = join_path(path, &position.to_string());
            let call = as_object(call, &call_path, ctx)?;
            if self.tools_flushed {
                ctx.losses.dropped(
                    &call_path,
                    "tool call delta arrived after the finish reason and was ignored",
                    Some(&Value::Object(call.clone())),
                );
                continue;
            }
            let index =
                crate::util::get_u64(call, "index", &call_path, ctx)?.unwrap_or(position as u64);
            let buffer = self.tool_calls.entry(index).or_default();
            buffer.array_position.get_or_insert(position);
            if let Some(id) = get_string(call, "id", &call_path, ctx)? {
                if let Some(existing) = &buffer.id
                    && existing != &id
                {
                    ctx.losses.approximated(
                        join_path(&call_path, "id"),
                        "tool call id changed mid-stream; the first id was kept",
                        None,
                    );
                } else {
                    buffer.id = Some(id);
                    buffer.id_position.get_or_insert(position);
                }
            }
            if let Some(kind) = get_string(call, "type", &call_path, ctx)? {
                match kind.as_str() {
                    "function" => buffer.custom = false,
                    "custom" => buffer.custom = true,
                    other => {
                        ctx.losses.dropped(
                            join_path(&call_path, "type"),
                            format!("unsupported streamed tool call type `{other}`"),
                            None,
                        );
                        buffer.dropped = true;
                    }
                }
            }
            if buffer.custom {
                if let Some(custom) = get_object(call, "custom", &call_path, ctx)? {
                    let custom_path = join_path(&call_path, "custom");
                    if let Some(name) = get_string(custom, "name", &custom_path, ctx)? {
                        set_stream_tool_name(buffer, name, &join_path(&custom_path, "name"), ctx);
                    }
                    if let Some(input) = get_string(custom, "input", &custom_path, ctx)? {
                        buffer.arguments_position.get_or_insert(position);
                        buffer.arguments.push_str(&input);
                    }
                    ctx.unknown_fields(custom, &["name", "input"], &custom_path);
                }
            } else if let Some(function) = get_object(call, "function", &call_path, ctx)? {
                let function_path = join_path(&call_path, "function");
                if let Some(name) = get_string(function, "name", &function_path, ctx)? {
                    set_stream_tool_name(buffer, name, &join_path(&function_path, "name"), ctx);
                }
                if let Some(arguments) = get_string(function, "arguments", &function_path, ctx)? {
                    buffer.arguments_position.get_or_insert(position);
                    buffer.arguments.push_str(&arguments);
                }
                ctx.unknown_fields(function, &["name", "arguments"], &function_path);
            }
            ctx.unknown_fields(
                call,
                &["index", "id", "type", "function", "custom"],
                &call_path,
            );
        }
        Ok(())
    }

    fn ensure_block(&mut self, kind: ActiveBlock, ctx: &mut Ctx<'_>) -> String {
        if self.active == Some(kind) {
            return String::new();
        }
        let mut output = self.close_active();
        let index = self.block_index;
        self.block_index += 1;
        self.active = Some(kind);
        let block = match kind {
            ActiveBlock::Text => json!({"type": "text", "text": ""}),
            ActiveBlock::Thinking => {
                ctx.losses.synthesized(
                    "/content_block/signature",
                    "OpenAI reasoning has no Anthropic thinking signature; an empty signature was emitted",
                    None,
                );
                json!({"type": "thinking", "thinking": "", "signature": ""})
            }
        };
        output.push_str(&event_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": block
            })
            .to_string(),
        ));
        output
    }

    fn close_active(&mut self) -> String {
        let Some(kind) = self.active.take() else {
            return String::new();
        };
        let index = self.block_index - 1;
        let mut output = String::new();
        if kind == ActiveBlock::Thinking {
            // Anthropic sends a signature_delta just before closing a thinking
            // block. OpenAI reasoning has no signature, so an empty one is
            // synthesized (reported when the block opens).
            output.push_str(&event_frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {"type": "signature_delta", "signature": ""}
                })
                .to_string(),
            ));
        }
        output.push_str(&event_frame(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": index}).to_string(),
        ));
        output
    }

    fn flush_tools(&mut self, ctx: &mut Ctx<'_>) -> String {
        if self.tools_flushed {
            return String::new();
        }
        self.tools_flushed = true;
        let mut output = self.close_active();
        while let Some((_index, buffer)) = self.tool_calls.pop_first() {
            if buffer.dropped {
                continue;
            }
            let fallback_position = buffer.array_position.unwrap_or(0);
            let id_position = buffer.id_position.unwrap_or(fallback_position);
            let arguments_position = buffer.arguments_position.unwrap_or(fallback_position);
            let legacy = buffer.legacy;
            let (Some(id), Some(name)) = (buffer.id, buffer.name) else {
                ctx.losses.dropped(
                    if legacy {
                        "/choices/0/delta/function_call".to_owned()
                    } else {
                        format!("/choices/0/delta/tool_calls/{fallback_position}")
                    },
                    "tool call never received both an id and a name; it was dropped",
                    None,
                );
                continue;
            };
            let id_path = if legacy {
                "/choices/0/delta/function_call/id".to_owned()
            } else {
                format!("/choices/0/delta/tool_calls/{id_position}/id")
            };
            let id = match crate::util::sanitized_anthropic_tool_id(&id) {
                Some(sanitized) => {
                    ctx.losses.invalid(
                        &id_path,
                        "tool id does not match the Anthropic `^[a-zA-Z0-9_-]+$` pattern; a deterministic sanitized id was synthesized",
                        Some(&Value::String(id.clone())),
                    );
                    sanitized
                }
                None => id,
            };
            if !self.emitted_tool_ids.insert(id.clone()) {
                ctx.losses.dropped(
                    &id_path,
                    format!(
                        "duplicate tool_use id `{id}`; Anthropic streams require unique tool_use ids, so this call was dropped"
                    ),
                    Some(&Value::String(id.clone())),
                );
                continue;
            }
            let name_path = if legacy {
                "/choices/0/delta/function_call/name".to_owned()
            } else {
                format!(
                    "/choices/0/delta/tool_calls/{id_position}/{}",
                    if buffer.custom {
                        "custom/name"
                    } else {
                        "function/name"
                    }
                )
            };
            let name = crate::util::sanitize_anthropic_name(&name, 128, &name_path, ctx);
            let arguments_path = if legacy {
                "/choices/0/delta/function_call/arguments".to_owned()
            } else if buffer.custom {
                format!("/choices/0/delta/tool_calls/{arguments_position}/custom/input")
            } else {
                format!("/choices/0/delta/tool_calls/{arguments_position}/function/arguments")
            };
            let arguments = if buffer.custom {
                ctx.losses.approximated(
                    &arguments_path,
                    "custom tool call input was wrapped in a JSON object for Anthropic tool_use",
                    None,
                );
                serde_json::to_string(&json!({"input": buffer.arguments}))
                    .unwrap_or_else(|_| "{\"input\":\"\"}".into())
            } else {
                sanitize_stream_tool_arguments(&buffer.arguments, &arguments_path, ctx)
            };
            let block_index = self.block_index;
            self.block_index += 1;
            self.emitted_tool_use = true;
            output.push_str(&event_frame(
                "content_block_start",
                &json!({
                    "type": "content_block_start",
                    "index": block_index,
                    "content_block": {
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": {}
                    }
                })
                .to_string(),
            ));
            output.push_str(&event_frame(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": block_index,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": arguments
                    }
                })
                .to_string(),
            ));
            output.push_str(&event_frame(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": block_index}).to_string(),
            ));
        }
        output
    }

    fn emit_message_start(&mut self, _created: i64, ctx: &mut Ctx<'_>) -> String {
        if self.usage.input_tokens.is_none() {
            ctx.losses.synthesized(
                "/message/usage/input_tokens",
                "OpenAI stream did not report input token usage at message start; 0 was emitted",
                None,
            );
        }
        let usage = self.anthropic_start_usage(ctx);
        event_frame(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.message_id,
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": usage
                }
            })
            .to_string(),
        )
    }

    fn anthropic_start_usage(&self, ctx: &mut Ctx<'_>) -> Value {
        let mut map = Map::new();
        map.insert(
            "input_tokens".into(),
            Value::Number(self.usage.input_tokens.unwrap_or(0).into()),
        );
        map.insert(
            "output_tokens".into(),
            Value::Number(self.usage.output_tokens.unwrap_or(0).into()),
        );
        if let Some(value) = self.usage.cache_read_tokens {
            map.insert(
                "cache_read_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        if let Some(value) = self.usage.cache_write_total() {
            map.insert(
                "cache_creation_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        if let Some(tier) = self.service_tier {
            map.insert(
                "service_tier".into(),
                Value::String(
                    crate::convert::service_tier_to_anthropic_response(tier, "/service_tier", ctx)
                        .into(),
                ),
            );
        }
        Value::Object(map)
    }

    fn anthropic_delta_usage(&self, ctx: &mut Ctx<'_>) -> Value {
        if let Some(total) = self.usage.total_tokens {
            let derived = self
                .usage
                .input_tokens
                .unwrap_or(0)
                .saturating_add(self.usage.cache_read_tokens.unwrap_or(0))
                .saturating_add(self.usage.cache_write_total().unwrap_or(0))
                .saturating_add(self.usage.output_tokens.unwrap_or(0));
            if total != derived {
                ctx.losses.approximated(
                    "/usage/total_tokens",
                    "total_tokens was recomputed from input and output tokens",
                    Some(&Value::Number(total.into())),
                );
            }
        }
        let mut map = Map::new();
        map.insert(
            "output_tokens".into(),
            Value::Number(self.usage.output_tokens.unwrap_or(0).into()),
        );
        if let Some(value) = self.usage.input_tokens {
            map.insert("input_tokens".into(), Value::Number(value.into()));
        }
        if let Some(value) = self.usage.cache_read_tokens {
            map.insert(
                "cache_read_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        if let Some(value) = self.usage.cache_write_total() {
            map.insert(
                "cache_creation_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        if let Some(value) = self.usage.reasoning_tokens {
            map.insert(
                "output_tokens_details".into(),
                json!({"thinking_tokens": value}),
            );
        }
        if let Some(tool_use) =
            crate::convert::anthropic_messages::response::encode_server_tool_use(&self.usage, ctx)
        {
            map.insert("server_tool_use".into(), tool_use);
        }
        Value::Object(map)
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if !self.started {
            return Err(Error::InvalidSse(
                "OpenAI stream ended before a message_start was produced".into(),
            ));
        }
        let mut output = String::new();
        output.push_str(&self.flush_tools(ctx));
        // A late content delta can reopen a block after `finish_reason` already
        // flushed tools; make sure it is closed before `message_delta`.
        output.push_str(&self.close_active());
        if self.block_index == 0 {
            ctx.losses.synthesized(
                "/choices/0/message/content",
                "the OpenAI stream produced no content blocks; the Anthropic message content is empty",
                None,
            );
        }
        if self.usage.is_empty() {
            ctx.losses.synthesized(
                "/usage",
                "OpenAI stream contained no usage; zero Anthropic usage was emitted",
                None,
            );
        }
        if let Some(tokens) = self.usage.audio_input_tokens {
            ctx.losses.dropped(
                "/usage/prompt_tokens_details/audio_tokens",
                "Anthropic usage has no audio token counters",
                Some(&Value::Number(tokens.into())),
            );
        }
        if let Some(tokens) = self.usage.audio_output_tokens {
            ctx.losses.dropped(
                "/usage/completion_tokens_details/audio_tokens",
                "Anthropic usage has no audio token counters",
                Some(&Value::Number(tokens.into())),
            );
        }
        if let Some(tokens) = self.usage.accepted_prediction_tokens {
            ctx.losses.dropped(
                "/usage/completion_tokens_details/accepted_prediction_tokens",
                "Anthropic usage has no prediction token counters",
                Some(&Value::Number(tokens.into())),
            );
        }
        if let Some(tokens) = self.usage.rejected_prediction_tokens {
            ctx.losses.dropped(
                "/usage/completion_tokens_details/rejected_prediction_tokens",
                "Anthropic usage has no prediction token counters",
                Some(&Value::Number(tokens.into())),
            );
        }
        let Some(stop) = self.stop.clone() else {
            ctx.losses.synthesized(
                "/finish_reason",
                "OpenAI stream ended without a finish reason; the stream was terminated",
                None,
            );
            output.push_str(&event_frame(
                "error",
                &json!({
                    "type": "error",
                    "error": {
                        "type": "api_error",
                        "message": "upstream stream ended before a finish reason"
                    }
                })
                .to_string(),
            ));
            self.stopped = true;
            return Ok(output);
        };
        output.push_str(&event_frame(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": stop_to_anthropic(
                        &crate::convert::reconcile_stop_with_tools(
                            &stop,
                            self.emitted_tool_use,
                            "/choices/0/finish_reason",
                            ctx,
                        ),
                        "/choices/0/finish_reason",
                        ctx,
                    ),
                    "stop_sequence": Value::Null
                },
                "usage": self.anthropic_delta_usage(ctx)
            })
            .to_string(),
        ));
        output.push_str(&event_frame(
            "message_stop",
            &json!({"type": "message_stop"}).to_string(),
        ));
        self.stopped = true;
        Ok(output)
    }
}

impl SseTranscoder for OpenAiToAnthropic {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if event.data.trim() == "[DONE]" {
            let mut ctx = Ctx::new(
                Direction::Output,
                Format::OpenAiChatCompletions,
                Format::AnthropicMessages,
                options,
            );
            let result = self.finish_stream(&mut ctx);
            self.merge_ctx(ctx);
            return result;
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
            Format::AnthropicMessages,
            options,
        );
        let result = self.process_value(&value, &mut ctx);
        self.merge_ctx(ctx);
        result
    }

    fn finish(&mut self, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiChatCompletions,
            Format::AnthropicMessages,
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

/// Sanitize the accumulated OpenAI tool arguments into a JSON object, matching
/// the non-streaming conversion. Invalid or non-object arguments become `{}`
/// and the replacement is reported as an `Invalid` loss.
fn set_stream_tool_name(buffer: &mut ToolCallBuffer, name: String, path: &str, ctx: &mut Ctx<'_>) {
    if let Some(existing) = &buffer.name
        && existing != &name
    {
        ctx.losses.approximated(
            path,
            "tool call name changed mid-stream; the first name was kept",
            None,
        );
    } else {
        buffer.name = Some(name);
    }
}

fn sanitize_stream_tool_arguments(arguments: &str, path: &str, ctx: &mut Ctx<'_>) -> String {
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        ctx.losses.synthesized(
            path,
            "empty tool arguments were replaced with an empty object",
            None,
        );
        return "{}".into();
    }
    if trimmed.starts_with('{') {
        if serde_json::from_str::<serde::de::IgnoredAny>(arguments).is_err() {
            ctx.losses.invalid(
                path,
                "streamed tool arguments are not valid JSON; an empty object was emitted instead",
                Some(&Value::String(arguments.to_owned())),
            );
            return "{}".into();
        }
        return arguments.to_owned();
    }
    match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(_)) => arguments.to_owned(),
        Ok(other) => {
            ctx.losses.invalid(
                path,
                format!(
                    "streamed tool arguments are a JSON {}, not an object; an empty object was emitted instead",
                    crate::util::type_name(&other)
                ),
                Some(&other),
            );
            "{}".into()
        }
        Err(error) => {
            ctx.losses.invalid(
                path,
                format!(
                    "streamed tool arguments are not valid JSON: {error}; an empty object was emitted instead"
                ),
                Some(&Value::String(arguments.to_owned())),
            );
            "{}".into()
        }
    }
}
