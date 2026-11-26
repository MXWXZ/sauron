use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    ConversionOptions, Direction, Error, Format, Loss, StreamUsage,
    convert::{SseTranscoder, stop_to_openai, thinking_field},
    ir::{ErrorBody, StopReason, Usage},
    loss::LossCollector,
    sse::{SseEvent, data_frame},
    util::{Ctx, as_object, get_object, get_string, get_u64, join_path, required_string},
};

use super::response::decode_usage;

/// Report Anthropic `message_start.message` fields that neither OpenAI stream
/// target can represent. Shared by the Chat and Responses transcoders so they
/// cannot drift.
pub(crate) fn report_ignored_message_start_fields(message: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(content) = message.get("content").and_then(Value::as_array)
        && !content.is_empty()
    {
        ctx.losses.dropped(
            "/message/content",
            "message_start content is expected to be empty; it was ignored",
            None,
        );
    }
    for field in [
        "container",
        "diagnostics",
        "stop_details",
        "stop_reason",
        "stop_sequence",
    ] {
        // Responses carries cache diagnostics through
        // `prompt_cache_diagnostics`; the Responses transcoder reads them
        // before calling this shared reporter.
        if field == "diagnostics" && ctx.to == Format::OpenAiResponses {
            continue;
        }
        if let Some(value) = message.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("/message", field),
                format!(
                    "Anthropic message field `{field}` has no representation in the target protocol"
                ),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        message,
        &[
            "id",
            "type",
            "role",
            "model",
            "content",
            "usage",
            "container",
            "diagnostics",
            "stop_details",
            "stop_reason",
            "stop_sequence",
        ],
        "/message",
    );
}

/// Report Anthropic `message_delta.delta` fields shared by both OpenAI targets.
pub(crate) fn report_ignored_message_delta_fields(delta: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    for field in ["container", "stop_details"] {
        if let Some(value) = delta.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("/delta", field),
                format!("Anthropic `{field}` has no representation in the target protocol"),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        delta,
        &["stop_reason", "stop_sequence", "container", "stop_details"],
        "/delta",
    );
}

/// Report Anthropic `message_delta.usage` fields shared by both OpenAI targets.
pub(crate) fn report_ignored_delta_usage_fields(
    usage: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    ctx.unknown_fields(
        usage,
        &[
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "output_tokens_details",
            "server_tool_use",
            "service_tier",
            "speed",
        ],
        path,
    );
}

#[derive(Clone, Copy)]
struct ToolBlockState {
    openai_index: u64,
    prefilled: bool,
    args_seen: bool,
}

#[derive(serde::Serialize)]
struct Chunk<'a, C> {
    id: &'a str,
    object: &'static str,
    created: i64,
    model: &'a str,
    choices: C,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'a str>,
}

#[derive(serde::Serialize)]
struct ChunkChoice {
    index: u32,
    delta: Value,
    logprobs: (),
    finish_reason: Value,
}

pub(crate) struct AnthropicToOpenAi {
    losses: LossCollector,
    started: bool,
    stopped: bool,
    message_id: String,
    model: String,
    created: i64,
    tool_index: u64,
    tool_blocks: BTreeMap<u64, ToolBlockState>,
    /// Source index of the last text block, used to report merged text blocks.
    last_text_block: Option<u64>,
    /// Whether any text or tool_use block has been emitted.
    seen_text_or_tool: bool,
    /// Number of thinking blocks emitted so far.
    thinking_blocks: u64,
    usage: Usage,
    stop: Option<StopReason>,
    stop_sequence: Option<String>,
    openai_service_tier: Option<String>,
    stream_usage: StreamUsage,
}

impl AnthropicToOpenAi {
    pub(crate) fn new() -> Self {
        Self {
            losses: LossCollector::default(),
            started: false,
            stopped: false,
            message_id: String::new(),
            model: String::new(),
            created: 0,
            tool_index: 0,
            tool_blocks: BTreeMap::new(),
            last_text_block: None,
            seen_text_or_tool: false,
            thinking_blocks: 0,
            usage: Usage::default(),
            stop: None,
            stop_sequence: None,
            openai_service_tier: None,
            stream_usage: StreamUsage::default(),
        }
    }

    fn process_value(
        &mut self,
        event_name: Option<&str>,
        value: &Value,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        // DeepSeek (and some gateways) can emit an unnamed frame whose payload
        // already is an OpenAI error object, for example when waiting for
        // generation to start times out. Complete frames are forwarded; a
        // partial frame is normalized so the target remains a valid OpenAI
        // error envelope.
        if value.get("error").is_some_and(Value::is_object) && value.get("type").is_none() {
            let error = value.get("error").and_then(Value::as_object);
            let message = error
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("provider stream error")
                .to_owned();
            let code = error
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let param = error
                .and_then(|error| error.get("param"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let kind = error
                .and_then(|error| error.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("api_error")
                .to_owned();
            if error.and_then(|error| error.get("type")).is_none() {
                ctx.losses.synthesized(
                    "/error",
                    "partial provider error frame lacked `type`; a standard OpenAI error envelope was synthesized",
                    Some(value),
                );
            }
            let error = ErrorBody {
                kind,
                message,
                code,
                param,
                request_id: None,
                misalignment: None,
                dialect: crate::ir::ErrorDialect::OpenAi,
            };
            let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(data_frame(&rendered.to_string()));
        }
        let map = as_object(value, "", ctx)?;
        let kind = get_string(map, "type", "", ctx)?
            .or_else(|| event_name.map(str::to_owned))
            .ok_or_else(|| ctx.invalid("", "Anthropic stream event has no type"))?;

        match kind.as_str() {
            "error" => {
                let error = super::error::decode(value, ctx)?;
                let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
                self.stopped = true;
                Ok(data_frame(&rendered.to_string()))
            }
            "message_start" => self.handle_message_start(map, ctx),
            "content_block_start" => self.handle_block_start(map, ctx),
            "content_block_delta" => self.handle_block_delta(map, ctx),
            "content_block_stop" => self.handle_block_stop(map, ctx),
            "message_delta" => self.handle_message_delta(map, ctx),
            "message_stop" => {
                ctx.unknown_fields(map, &["type"], "");
                self.handle_message_stop(ctx)
            }
            "ping" => Ok(String::new()),
            other => {
                ctx.losses.dropped(
                    format!("/events/{other}"),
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
            ctx.losses.dropped(
                "/message_start",
                "duplicate Anthropic message_start was ignored",
                None,
            );
            return Ok(String::new());
        }
        let message = get_object(map, "message", "", ctx)?
            .ok_or_else(|| ctx.invalid("/message", "message_start is missing `message`"))?;
        self.message_id = required_string(message, "id", "/message", ctx)?;
        self.model = required_string(message, "model", "/message", ctx)?;
        self.created = ctx.options.timestamp_now();
        ctx.losses.synthesized(
            "/created",
            "Anthropic messages have no creation timestamp; a value was synthesized",
            None,
        );
        if let Some(tier) = get_string(message, "type", "/message", ctx)?
            && tier != "message"
        {
            ctx.losses.approximated(
                "/message/type",
                format!("unexpected Anthropic object type `{tier}`; parsed as a message"),
                None,
            );
        }
        if let Some(role) = get_string(message, "role", "/message", ctx)?
            && role != "assistant"
        {
            ctx.losses.approximated(
                "/message/role",
                format!("unexpected Anthropic response role `{role}`"),
                None,
            );
        }
        if let Some(usage) = get_object(message, "usage", "/message", ctx)? {
            self.usage = decode_usage(usage, "/message/usage", ctx)?;
        }
        report_ignored_message_start_fields(message, ctx);
        ctx.unknown_fields(map, &["type", "message"], "");

        self.openai_service_tier = crate::convert::openai_response_service_tier(
            self.usage.service_tier,
            self.usage.speed,
            crate::Format::OpenAiChatCompletions,
            "/message/usage/service_tier",
            ctx,
        );
        self.started = true;
        Ok(self.data_chunk(json!({"role": "assistant", "content": ""}), Value::Null))
    }

    fn handle_block_start(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let index = get_u64(map, "index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/index", "content_block_start is missing `index`"))?;
        let block = get_object(map, "content_block", "", ctx)?.ok_or_else(|| {
            ctx.invalid(
                "/content_block",
                "content_block_start is missing `content_block`",
            )
        })?;
        let kind = required_string(block, "type", "/content_block", ctx)?;
        // `index` is a sibling of `content_block` in the event, so loss paths
        // point at fields of the `content_block` object itself.
        let path = "/content_block";
        let mut output = String::new();
        match kind.as_str() {
            "text" => output.push_str(&self.handle_text_block_start(block, index, ctx)?),
            "thinking" => {
                output.push_str(&self.handle_thinking_block_start(block, ctx)?);
            }
            "tool_use" => {
                output.push_str(&self.handle_tool_use_block_start(block, index, ctx)?);
            }
            "redacted_thinking" => {
                ctx.losses.dropped(
                    path,
                    "redacted thinking has no OpenAI Chat Completions representation",
                    None,
                );
                ctx.unknown_fields(block, &["type", "data"], "/content_block");
            }
            other => {
                ctx.losses.dropped(
                    path,
                    format!("Anthropic `{other}` content block has no OpenAI representation"),
                    Some(&Value::Object(block.clone())),
                );
            }
        }
        ctx.unknown_fields(map, &["type", "index", "content_block"], "");
        Ok(output)
    }

    fn handle_text_block_start(
        &mut self,
        block: &Map<String, Value>,
        index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.seen_text_or_tool = true;
        if self.last_text_block.is_some() {
            ctx.losses.approximated(
                "/content_block",
                "multiple Anthropic text blocks were merged into one OpenAI text stream; the block boundary was dropped",
                None,
            );
        }
        self.last_text_block = Some(index);
        let mut output = String::new();
        if let Some(text) = get_string(block, "text", "/content_block", ctx)?
            && !text.is_empty()
        {
            output.push_str(&self.text_chunk(&text));
        }
        if let Some(citations) = block
            .get("citations")
            .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
        {
            ctx.losses.dropped(
                join_path("/content_block", "citations"),
                "OpenAI Chat Completions has no citations",
                Some(citations),
            );
        }
        ctx.unknown_fields(block, &["type", "text", "citations"], "/content_block");
        Ok(output)
    }

    fn handle_thinking_block_start(
        &mut self,
        block: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.seen_text_or_tool {
            ctx.losses.reordered(
                "/content_block",
                "Anthropic thinking after text or tool_use cannot preserve its ordering in the OpenAI reasoning field",
            );
        }
        self.thinking_blocks += 1;
        let mut output = String::new();
        if thinking_field(ctx.options).is_none() {
            ctx.losses.dropped(
                "/content_block",
                "Anthropic thinking content was discarded because the OpenAI reasoning field is disabled",
                None,
            );
        } else {
            if self.thinking_blocks > 1 {
                ctx.losses.approximated(
                    "/content_block",
                    "multiple Anthropic thinking blocks were concatenated into one OpenAI reasoning field; block boundaries were dropped",
                    None,
                );
            }
            let field = thinking_field(ctx.options).expect("checked above");
            ctx.losses.approximated(
                join_path("/content_block", "thinking"),
                format!(
                    "Anthropic thinking content was preserved in the non-standard OpenAI `{field}` field"
                ),
                None,
            );
            if let Some(text) = get_string(block, "thinking", "/content_block", ctx)?
                && !text.is_empty()
            {
                output.push_str(&self.thinking_chunk(&text, ctx.options));
            }
        }
        if let Some(signature) = get_string(block, "signature", "/content_block", ctx)?
            && !signature.is_empty()
        {
            ctx.losses.dropped(
                join_path("/content_block", "signature"),
                "OpenAI Chat Completions has no thinking signature field",
                None,
            );
        }
        ctx.unknown_fields(block, &["type", "thinking", "signature"], "/content_block");
        Ok(output)
    }

    fn handle_tool_use_block_start(
        &mut self,
        block: &Map<String, Value>,
        index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.seen_text_or_tool = true;
        let id = required_string(block, "id", "/content_block", ctx)?;
        let name = required_string(block, "name", "/content_block", ctx)?;
        let name = crate::util::sanitize_openai_chat_function_name(
            &name,
            &join_path("/content_block", "name"),
            ctx,
        );
        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
        let input_path = join_path("/content_block", "input");
        let arguments = match &input {
            Value::Object(map) if map.is_empty() => String::new(),
            Value::Object(_) => serde_json::to_string(&input).unwrap_or_default(),
            Value::Null => {
                ctx.losses.invalid(
                    &input_path,
                    "Anthropic tool_use input must be an object; null was replaced with an empty object",
                    Some(&input),
                );
                String::new()
            }
            other => {
                ctx.losses.invalid(
                    &input_path,
                    "Anthropic tool_use input must be an object; the non-object value was replaced with an empty object",
                    Some(other),
                );
                String::new()
            }
        };
        if block
            .get("cache_control")
            .is_some_and(|value| !value.is_null())
        {
            ctx.losses.dropped(
                join_path("/content_block", "cache_control"),
                "OpenAI tool calls cannot carry a cache breakpoint",
                None,
            );
        }
        for field in ["caller", "toolset_name"] {
            if let Some(value) = block.get(field).filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    join_path("/content_block", field),
                    format!("OpenAI tool calls have no `{field}` field"),
                    Some(value),
                );
            }
        }
        let tool_index = self.tool_index;
        self.tool_index += 1;
        self.tool_blocks.insert(
            index,
            ToolBlockState {
                openai_index: tool_index,
                prefilled: !arguments.is_empty(),
                args_seen: false,
            },
        );
        let output = self.tool_start_chunk(tool_index, &id, &name, &arguments);
        ctx.unknown_fields(
            block,
            &[
                "type",
                "id",
                "name",
                "input",
                "cache_control",
                "caller",
                "toolset_name",
            ],
            "/content_block",
        );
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
        let output = match kind.as_str() {
            "text_delta" => {
                let text = required_string(delta, "text", "/delta", ctx)?;
                self.text_chunk(&text)
            }
            "thinking_delta" => {
                let text = required_string(delta, "thinking", "/delta", ctx)?;
                if thinking_field(ctx.options).is_none() {
                    ctx.losses.dropped(
                        "/delta/thinking",
                        "Anthropic thinking content was discarded because the OpenAI reasoning field is disabled",
                        None,
                    );
                    String::new()
                } else {
                    self.thinking_chunk(&text, ctx.options)
                }
            }
            "signature_delta" => {
                ctx.losses.dropped(
                    "/delta/signature",
                    "OpenAI Chat Completions has no thinking signature field",
                    None,
                );
                String::new()
            }
            "input_json_delta" => {
                let partial = required_string(delta, "partial_json", "/delta", ctx)?;
                let Some(state) = self.tool_blocks.get(&index).copied() else {
                    ctx.losses.dropped(
                        "/delta/partial_json",
                        "tool input delta had no matching tool_use block",
                        None,
                    );
                    ctx.unknown_fields(delta, &["type", "partial_json"], "/delta");
                    ctx.unknown_fields(map, &["type", "index", "delta"], "");
                    return Ok(String::new());
                };
                if state.prefilled {
                    ctx.losses.dropped(
                        "/delta/partial_json",
                        "tool input was already present on content_block_start; the delta was ignored",
                        None,
                    );
                    String::new()
                } else {
                    if let Some(state) = self.tool_blocks.get_mut(&index) {
                        state.args_seen = true;
                    }
                    self.tool_arguments_chunk(state.openai_index, &partial)
                }
            }
            "citations_delta" => {
                ctx.losses.dropped(
                    "/delta/citation",
                    "OpenAI Chat Completions has no citations",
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
        ctx.unknown_fields(
            delta,
            &[
                "type",
                "text",
                "thinking",
                "signature",
                "partial_json",
                "citation",
            ],
            "/delta",
        );
        ctx.unknown_fields(map, &["type", "index", "delta"], "");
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
        let output = if let Some(state) = self.tool_blocks.get(&index).copied() {
            if !state.prefilled && !state.args_seen {
                // content_block_start carried an empty input object and no deltas followed.
                self.tool_arguments_chunk(state.openai_index, "{}")
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        ctx.unknown_fields(map, &["type", "index"], "");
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
        if let Some(reason) = get_string(delta, "stop_reason", "/delta", ctx)? {
            self.stop = Some(super::response::parse_stop_reason(
                &reason,
                "/delta/stop_reason",
                ctx,
            ));
            if let Some(sequence) = get_string(delta, "stop_sequence", "/delta", ctx)? {
                self.stop_sequence = Some(sequence);
            }
        }
        report_ignored_message_delta_fields(delta, ctx);
        if let Some(usage) = get_object(map, "usage", "", ctx)? {
            self.merge_delta_usage(usage, "/usage", ctx)?;
        }
        ctx.unknown_fields(map, &["type", "delta", "usage"], "");
        Ok(String::new())
    }

    fn merge_delta_usage(
        &mut self,
        usage: &Map<String, Value>,
        path: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), Error> {
        if let Some(value) = get_u64(usage, "input_tokens", path, ctx)? {
            self.usage.input_tokens = Some(value);
        }
        if let Some(value) = get_u64(usage, "output_tokens", path, ctx)? {
            self.usage.output_tokens = Some(value);
        }
        if let Some(value) = get_u64(usage, "cache_read_input_tokens", path, ctx)? {
            self.usage.cache_read_tokens = Some(value);
        }
        if let Some(value) = get_u64(usage, "cache_creation_input_tokens", path, ctx)? {
            self.usage.cache_write_tokens = Some(value);
        }
        if let Some(speed) = get_string(usage, "speed", path, ctx)? {
            self.usage.speed = match speed.as_str() {
                "standard" => Some(crate::ir::Speed::Standard),
                "fast" => Some(crate::ir::Speed::Fast),
                other => {
                    ctx.losses.dropped(
                        join_path(path, "speed"),
                        format!("unknown Anthropic usage speed `{other}`"),
                        None,
                    );
                    None
                }
            };
        }
        if let Some(tier) = get_string(usage, "service_tier", path, ctx)? {
            self.usage.service_tier =
                super::response::parse_service_tier(&tier, &join_path(path, "service_tier"), ctx);
        }
        self.openai_service_tier = crate::convert::openai_response_service_tier(
            self.usage.service_tier,
            self.usage.speed,
            crate::Format::OpenAiChatCompletions,
            "/usage/service_tier",
            ctx,
        );
        if let Some(details) = get_object(usage, "output_tokens_details", path, ctx)? {
            self.usage.reasoning_tokens = get_u64(
                details,
                "thinking_tokens",
                &join_path(path, "output_tokens_details"),
                ctx,
            )?;
        }
        if let Some(tool_use) = get_object(usage, "server_tool_use", path, ctx)? {
            let tool_path = join_path(path, "server_tool_use");
            self.usage.web_search_requests =
                get_u64(tool_use, "web_search_requests", &tool_path, ctx)?;
            self.usage.web_fetch_requests =
                get_u64(tool_use, "web_fetch_requests", &tool_path, ctx)?;
        }
        report_ignored_delta_usage_fields(usage, path, ctx);
        Ok(())
    }

    fn handle_message_stop(&mut self, ctx: &mut Ctx<'_>) -> Result<String, Error> {
        self.require_started(ctx)?;
        if self.stopped {
            return Ok(String::new());
        }
        let mut output = String::new();
        let finish_reason = match &self.stop {
            Some(stop) => stop_to_openai(stop, "/delta/stop_reason", ctx).to_owned(),
            None => {
                ctx.losses.synthesized(
                    "/stop_reason",
                    "Anthropic stream ended without a stop reason; the stream was terminated",
                    None,
                );
                self.stopped = true;
                return Ok(data_frame(
                    &json!({
                        "error": {
                            "type": "api_error",
                            "message": "upstream stream ended before a stop reason",
                            "code": "stream_truncated",
                            "param": Value::Null
                        }
                    })
                    .to_string(),
                ));
            }
        };
        if let Some(sequence) = &self.stop_sequence {
            let description = if matches!(&self.stop, Some(StopReason::StopSequence)) {
                "the matched Anthropic stop sequence has no OpenAI representation"
            } else {
                "OpenAI Chat Completions has no matched stop-sequence field"
            };
            ctx.losses.dropped(
                "/delta/stop_sequence",
                description,
                Some(&Value::String(sequence.clone())),
            );
        }
        output.push_str(&self.data_chunk(json!({}), Value::String(finish_reason)));
        if self.stream_usage == StreamUsage::Include {
            if self.usage.is_empty() {
                ctx.losses.synthesized(
                    "/usage",
                    "Anthropic stream contained no usage; OpenAI usage was omitted",
                    None,
                );
            } else {
                let usage =
                    crate::convert::openai_chat::response::encode_usage(&self.usage, "/usage", ctx);
                output.push_str(&self.usage_chunk(usage));
            }
        }
        output.push_str(&data_frame("[DONE]"));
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

    fn data_chunk(&self, delta: Value, finish_reason: Value) -> String {
        let chunk = Chunk {
            id: &self.message_id,
            object: "chat.completion.chunk",
            created: self.created,
            model: &self.model,
            choices: [ChunkChoice {
                index: 0,
                delta,
                logprobs: (),
                finish_reason,
            }],
            usage: (self.stream_usage == StreamUsage::Include).then_some(Value::Null),
            service_tier: self.openai_service_tier.as_deref(),
        };
        data_frame(&serde_json::to_string(&chunk).unwrap_or_default())
    }

    fn usage_chunk(&self, usage: Value) -> String {
        let chunk = Chunk {
            id: &self.message_id,
            object: "chat.completion.chunk",
            created: self.created,
            model: &self.model,
            choices: [(); 0],
            usage: Some(usage),
            service_tier: self.openai_service_tier.as_deref(),
        };
        data_frame(&serde_json::to_string(&chunk).unwrap_or_default())
    }

    fn text_chunk(&self, text: &str) -> String {
        self.data_chunk(json!({"content": text}), Value::Null)
    }

    fn thinking_chunk(&self, text: &str, options: &ConversionOptions) -> String {
        let Some(field) = thinking_field(options) else {
            return String::new();
        };
        let mut delta = Map::new();
        delta.insert(field.into(), Value::String(text.to_owned()));
        self.data_chunk(Value::Object(delta), Value::Null)
    }

    fn tool_start_chunk(&self, index: u64, id: &str, name: &str, arguments: &str) -> String {
        self.data_chunk(
            json!({
                "tool_calls": [{
                    "index": index,
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments}
                }]
            }),
            Value::Null,
        )
    }

    fn tool_arguments_chunk(&self, index: u64, arguments: &str) -> String {
        self.data_chunk(
            json!({
                "tool_calls": [{
                    "index": index,
                    "function": {"arguments": arguments}
                }]
            }),
            Value::Null,
        )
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
        if self.stop.is_some() {
            // `message_delta` already carried the finish reason and usage; only
            // the terminator is missing. Complete the Chat stream instead of
            // turning it into an error.
            ctx.losses.synthesized(
                "/message_stop",
                "Anthropic stream ended without message_stop; the finish was synthesized",
                None,
            );
            return self.handle_message_stop(ctx);
        }
        ctx.losses.synthesized(
            "/message_stop",
            "Anthropic stream ended without message_stop; the stream was terminated",
            None,
        );
        self.stopped = true;
        Ok(data_frame(
            &json!({
                "error": {
                    "type": "api_error",
                    "message": "upstream stream ended before message_stop",
                    "code": "stream_truncated",
                    "param": Value::Null
                }
            })
            .to_string(),
        ))
    }
}

impl SseTranscoder for AnthropicToOpenAi {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        self.stream_usage = options.stream_usage;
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
            Format::OpenAiChatCompletions,
            options,
        );
        let result = self.process_value(event.event.as_deref(), &value, &mut ctx);
        self.losses.merge(ctx.losses.take());
        result
    }

    fn finish(&mut self, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        self.stream_usage = options.stream_usage;
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::AnthropicMessages,
            Format::OpenAiChatCompletions,
            options,
        );
        let result = self.finish_stream(&mut ctx);
        self.losses.merge(ctx.losses.take());
        result
    }

    fn losses(&self) -> &[Loss] {
        self.losses.as_slice()
    }

    fn take_losses(&mut self) -> Vec<Loss> {
        self.losses.take()
    }
}
