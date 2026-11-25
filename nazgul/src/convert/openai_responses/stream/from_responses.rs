use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

use crate::{
    ConversionOptions, Direction, Error, Format, Loss, StreamUsage,
    convert::{
        SseTranscoder, service_tier_to_anthropic_response, service_tier_to_chat, stop_to_anthropic,
        stop_to_openai, thinking_field,
    },
    ir::{ErrorBody, ServiceTier, StopReason, Usage},
    loss::LossCollector,
    sse::{SseEvent, data_frame, event_frame},
    util::{Ctx, as_object, get_object, get_string, get_u64, join_path, required_string},
};

use super::super::response::{decode_usage, report_stream_response_fields, stop_from_response};

fn response_error(value: &Map<String, Value>) -> Option<&Value> {
    value.get("error").filter(|error| error.is_object())
}

fn failed_error(map: &Map<String, Value>) -> Option<&Map<String, Value>> {
    map.get("response")
        .and_then(Value::as_object)
        .and_then(response_error)
        .and_then(Value::as_object)
}

fn error_body_from_event(map: &Map<String, Value>, ctx: &mut Ctx<'_>) -> Result<ErrorBody, Error> {
    let message = required_string(map, "message", "", ctx)?;
    let code = get_string(map, "code", "", ctx)?;
    let param = get_string(map, "param", "", ctx)?;
    Ok(ErrorBody {
        kind: code.unwrap_or_else(|| "api_error".into()),
        message,
        code: None,
        param,
        request_id: None,
    })
}

fn report_text_metadata(map: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    if map
        .get("annotations")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        ctx.losses.dropped(
            "/annotations",
            "the target protocol has no Responses text annotations",
            map.get("annotations"),
        );
    }
    if map
        .get("logprobs")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
    {
        ctx.losses.dropped(
            "/logprobs",
            "the target protocol has no Responses text logprobs",
            map.get("logprobs"),
        );
    }
}

fn message_start_usage(usage: &Usage) -> Value {
    let mut map = Map::new();
    map.insert(
        "input_tokens".into(),
        Value::Number(usage.input_tokens.unwrap_or(0).into()),
    );
    map.insert(
        "output_tokens".into(),
        Value::Number(usage.output_tokens.unwrap_or(0).into()),
    );
    if let Some(value) = usage.cache_read_tokens {
        map.insert(
            "cache_read_input_tokens".into(),
            Value::Number(value.into()),
        );
    }
    if let Some(value) = usage.cache_write_total() {
        map.insert(
            "cache_creation_input_tokens".into(),
            Value::Number(value.into()),
        );
    }
    Value::Object(map)
}

fn anthropic_delta_usage(usage: &Usage, ctx: &mut Ctx<'_>) -> Value {
    let mut map = Map::new();
    map.insert(
        "output_tokens".into(),
        Value::Number(usage.output_tokens.unwrap_or(0).into()),
    );
    if let Some(value) = usage.input_tokens {
        map.insert("input_tokens".into(), Value::Number(value.into()));
    }
    if let Some(value) = usage.cache_read_tokens {
        map.insert(
            "cache_read_input_tokens".into(),
            Value::Number(value.into()),
        );
    }
    if let Some(value) = usage.cache_write_total() {
        map.insert(
            "cache_creation_input_tokens".into(),
            Value::Number(value.into()),
        );
    }
    if let Some(value) = usage.reasoning_tokens {
        map.insert(
            "output_tokens_details".into(),
            json!({"thinking_tokens": value}),
        );
    }
    if let Some(value) = usage.cache_write_5m_tokens {
        map.entry("cache_creation")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(creation) = map.get_mut("cache_creation").and_then(Value::as_object_mut) {
            creation.insert(
                "ephemeral_5m_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
    }
    if let Some(value) = usage.cache_write_1h_tokens {
        map.entry("cache_creation")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(creation) = map.get_mut("cache_creation").and_then(Value::as_object_mut) {
            creation.insert(
                "ephemeral_1h_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
    }
    if usage.cache_write_30m_tokens.is_some() || usage.cache_write_12h_tokens.is_some() {
        ctx.losses.dropped(
            "/usage/input_tokens_details/cache_write_tokens_details",
            "Anthropic cache-write TTL breakdown only supports 5m and 1h retention",
            None,
        );
    }
    if usage.web_search_requests.is_some() || usage.web_fetch_requests.is_some() {
        let mut tool_use = Map::new();
        if let Some(value) = usage.web_search_requests {
            tool_use.insert("web_search_requests".into(), Value::Number(value.into()));
        }
        if let Some(value) = usage.web_fetch_requests {
            tool_use.insert("web_fetch_requests".into(), Value::Number(value.into()));
        }
        map.insert("server_tool_use".into(), Value::Object(tool_use));
    }
    Value::Object(map)
}

struct ChatToolState {
    index: u64,
    arguments: String,
    emitted_arguments: bool,
    dropped: bool,
}

pub(crate) struct ResponsesToOpenAi {
    losses: LossCollector,
    started: bool,
    stopped: bool,
    id: String,
    model: String,
    created: i64,
    service_tier: Option<String>,
    usage: Usage,
    stop: Option<StopReason>,
    has_tools: bool,
    tools: BTreeMap<u64, ChatToolState>,
    next_tool: u64,
    text_deltas: HashSet<String>,
    refusal_deltas: HashSet<String>,
    reasoning_deltas: HashSet<String>,
    reported_items: HashSet<u64>,
    reported_encrypted: HashSet<u64>,
    reported_multipart: HashSet<String>,
    message_items: HashSet<u64>,
    reported_summary: bool,
    reported_unknown_item: bool,
    reported_unknown_event: bool,
    stream_usage: StreamUsage,
}

impl ResponsesToOpenAi {
    pub(crate) fn new() -> Self {
        Self {
            losses: LossCollector::default(),
            started: false,
            stopped: false,
            id: String::new(),
            model: String::new(),
            created: 0,
            service_tier: None,
            usage: Usage::default(),
            stop: None,
            has_tools: false,
            tools: BTreeMap::new(),
            next_tool: 0,
            text_deltas: HashSet::new(),
            refusal_deltas: HashSet::new(),
            reasoning_deltas: HashSet::new(),
            reported_items: HashSet::new(),
            reported_encrypted: HashSet::new(),
            reported_multipart: HashSet::new(),
            message_items: HashSet::new(),
            reported_summary: false,
            reported_unknown_item: false,
            reported_unknown_event: false,
            stream_usage: StreamUsage::default(),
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
        let map = as_object(value, "", ctx)?;
        let kind = map
            .get("type")
            .and_then(Value::as_str)
            .or(event_name)
            .unwrap_or_default();
        match kind {
            "response.created" | "response.in_progress" | "response.queued" => {
                self.handle_response_start(map, ctx)
            }
            "response.output_item.added" => self.handle_item_added(map, ctx),
            "response.output_item.done" => self.handle_item_done(map, ctx),
            "response.content_part.added" => self.handle_content_part(map, false, ctx),
            "response.content_part.done" => self.handle_content_part(map, true, ctx),
            "response.output_text.delta" => {
                self.require_started(ctx)?;
                report_text_metadata(map, ctx);
                let item_id = required_string(map, "item_id", "", ctx)?;
                let delta = required_string(map, "delta", "", ctx)?;
                self.text_deltas.insert(item_id);
                Ok(self.text_chunk(&delta))
            }
            "response.output_text.done" => {
                self.require_started(ctx)?;
                report_text_metadata(map, ctx);
                let item_id = required_string(map, "item_id", "", ctx)?;
                if self.text_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
                Ok(if text.is_empty() {
                    String::new()
                } else {
                    self.text_chunk(&text)
                })
            }
            "response.refusal.delta" => {
                self.require_started(ctx)?;
                let item_id = required_string(map, "item_id", "", ctx)?;
                let delta = required_string(map, "delta", "", ctx)?;
                self.refusal_deltas.insert(item_id);
                Ok(self.refusal_chunk(&delta))
            }
            "response.refusal.done" => {
                self.require_started(ctx)?;
                let item_id = required_string(map, "item_id", "", ctx)?;
                if self.refusal_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let refusal = get_string(map, "refusal", "", ctx)?.unwrap_or_default();
                Ok(if refusal.is_empty() {
                    String::new()
                } else {
                    self.refusal_chunk(&refusal)
                })
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.require_started(ctx)?;
                if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
                    self.reported_summary = true;
                    ctx.losses.approximated(
                        "/output",
                        "Responses reasoning summary was mapped to raw reasoning text; the summary/content distinction is lost",
                        None,
                    );
                }
                let item_id = required_string(map, "item_id", "", ctx)?;
                let delta = required_string(map, "delta", "", ctx)?;
                self.reasoning_deltas.insert(item_id);
                Ok(self.reasoning_chunk(&delta, ctx))
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                self.require_started(ctx)?;
                if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
                    self.reported_summary = true;
                    ctx.losses.approximated(
                        "/output",
                        "Responses reasoning summary was mapped to raw reasoning text; the summary/content distinction is lost",
                        None,
                    );
                }
                let item_id = required_string(map, "item_id", "", ctx)?;
                if self.reasoning_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
                Ok(if text.is_empty() {
                    String::new()
                } else {
                    self.reasoning_chunk(&text, ctx)
                })
            }
            "response.reasoning_summary_part.added" | "response.reasoning_summary_part.done" => {
                Ok(String::new())
            }
            "response.function_call_arguments.delta" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?
                    .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
                let delta = required_string(map, "delta", "", ctx)?;
                Ok(self.tool_arguments(output_index, &delta))
            }
            "response.function_call_arguments.done" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?
                    .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
                let arguments = get_string(map, "arguments", "", ctx)?.unwrap_or_default();
                Ok(self.tool_arguments_done(output_index, &arguments))
            }
            "response.custom_tool_call_input.delta" | "response.custom_tool_call_input.done" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                if self.reported_items.insert(output_index) {
                    ctx.losses.dropped(
                        "/output",
                        "streamed custom tool calls have no OpenAI Chat Completions stream representation",
                        None,
                    );
                }
                Ok(String::new())
            }
            "response.output_text.annotation.added" => {
                self.require_started(ctx)?;
                ctx.losses.dropped(
                    "/annotation",
                    "OpenAI Chat Completions has no citations",
                    map.get("annotation"),
                );
                Ok(String::new())
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.handle_response_end(map, ctx)
            }
            "error" => {
                let error = error_body_from_event(map, ctx)?;
                let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
                self.stopped = true;
                Ok(data_frame(&rendered.to_string()))
            }
            other => {
                if !self.started {
                    self.ensure_started(None, ctx)?;
                }
                if let Some(item_type) = map.get("item").and_then(|item| item.get("type")) {
                    if !self.reported_unknown_item {
                        self.reported_unknown_item = true;
                        ctx.losses.dropped(
                            "/events",
                            format!(
                                "Responses stream events for `{item_type}` items are not supported"
                            ),
                            None,
                        );
                    }
                } else if !self.reported_unknown_event {
                    self.reported_unknown_event = true;
                    ctx.losses.dropped(
                        "/events",
                        format!("unknown Responses stream event `{other}`"),
                        None,
                    );
                }
                Ok(String::new())
            }
        }
    }

    fn ensure_started(
        &mut self,
        response: Option<&Map<String, Value>>,
        ctx: &mut Ctx<'_>,
    ) -> Result<(), Error> {
        if self.started {
            return Ok(());
        }
        if let Some(response) = response {
            self.id = get_string(response, "id", "", ctx)?.unwrap_or_default();
            self.model = get_string(response, "model", "", ctx)?.unwrap_or_default();
            self.created = match crate::util::get_i64(response, "created_at", "", ctx)? {
                Some(created) => created,
                None => {
                    ctx.losses.synthesized(
                        "/response/created_at",
                        "Responses response has no creation timestamp; a value was synthesized",
                        None,
                    );
                    ctx.options.timestamp_now()
                }
            };
            if let Some(tier) = get_string(response, "service_tier", "", ctx)? {
                self.service_tier = crate::convert::openai_chat::response::parse_service_tier(
                    &tier,
                    "/response/service_tier",
                    ctx,
                )
                .map(|tier| service_tier_to_chat(tier, "/response/service_tier", ctx).to_owned());
            }
            if let Some(usage) = get_object(response, "usage", "", ctx)? {
                self.usage = decode_usage(usage, "/response/usage", ctx)?;
            }
        } else {
            self.created = ctx.options.timestamp_now();
            ctx.losses.synthesized(
                "/created_at",
                "Responses stream produced content before `response.created`; a creation timestamp was synthesized",
                None,
            );
        }
        self.started = true;
        Ok(())
    }

    fn handle_response_start(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.started {
            return Ok(String::new());
        }
        if let Some(response) = get_object(map, "response", "", ctx)? {
            report_stream_response_fields(response, ctx);
            self.ensure_started(Some(response), ctx)?;
        } else {
            self.ensure_started(None, ctx)?;
        }
        Ok(self.role_chunk())
    }

    fn handle_item_added(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let kind = required_string(item, "type", "/item", ctx)?;
        match kind.as_str() {
            "message" => {
                self.message_items.insert(output_index);
                if self.message_items.len() > 1 {
                    ctx.losses.approximated(
                        "/output",
                        "multiple Responses message items were concatenated into one OpenAI message; item boundaries were dropped",
                        None,
                    );
                }
                Ok(String::new())
            }
            "reasoning" => {
                self.report_encrypted(output_index, item, ctx);
                Ok(String::new())
            }
            "function_call" => {
                let call_id = get_string(item, "call_id", "/item", ctx)?.unwrap_or_default();
                let name = get_string(item, "name", "/item", ctx)?.unwrap_or_default();
                if call_id.is_empty() || name.is_empty() {
                    self.tools.insert(
                        output_index,
                        ChatToolState {
                            index: self.next_tool,
                            arguments: String::new(),
                            emitted_arguments: false,
                            dropped: true,
                        },
                    );
                    self.next_tool += 1;
                    ctx.losses.dropped(
                        "/item",
                        "streamed function call did not carry both a call id and a name; it was dropped",
                        Some(&Value::Object(item.clone())),
                    );
                    return Ok(String::new());
                }
                let name =
                    crate::util::sanitize_openai_chat_function_name(&name, "/item/name", ctx);
                for field in ["caller", "namespace"] {
                    if let Some(value) = item.get(field).filter(|value| !value.is_null()) {
                        ctx.losses.dropped(
                            join_path("/item", field),
                            format!("OpenAI Chat Completions tool calls have no `{field}` field"),
                            Some(value),
                        );
                    }
                }
                let arguments = get_string(item, "arguments", "/item", ctx)?.unwrap_or_default();
                let index = self.next_tool;
                self.next_tool += 1;
                self.has_tools = true;
                let emitted_arguments = !arguments.is_empty();
                self.tools.insert(
                    output_index,
                    ChatToolState {
                        index,
                        arguments,
                        emitted_arguments,
                        dropped: false,
                    },
                );
                let arguments = self
                    .tools
                    .get(&output_index)
                    .map(|tool| tool.arguments.as_str())
                    .unwrap_or_default();
                Ok(self.tool_chunk(index, &call_id, &name, arguments))
            }
            "custom_tool_call" => {
                self.tools.insert(
                    output_index,
                    ChatToolState {
                        index: self.next_tool,
                        arguments: String::new(),
                        emitted_arguments: false,
                        dropped: true,
                    },
                );
                self.next_tool += 1;
                ctx.losses.dropped(
                    "/output",
                    "streamed Responses custom tool calls have no OpenAI Chat Completions stream representation",
                    Some(&Value::Object(item.clone())),
                );
                Ok(String::new())
            }
            other => {
                if self.reported_items.insert(output_index) {
                    ctx.losses.dropped(
                        "/output",
                        format!(
                            "Responses output item type `{other}` has no OpenAI representation"
                        ),
                        Some(&Value::Object(item.clone())),
                    );
                }
                Ok(String::new())
            }
        }
    }

    fn handle_item_done(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let kind = required_string(item, "type", "/item", ctx)?;
        let mut output = String::new();
        match kind.as_str() {
            "message" => {
                if let Some(phase) = get_string(item, "phase", "/item", ctx)? {
                    ctx.losses.dropped(
                        "/item/phase",
                        format!(
                            "Responses message phase `{phase}` has no representation in OpenAI Chat Completions"
                        ),
                        item.get("phase"),
                    );
                }
                let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
                if !self.text_deltas.contains(&item_id) {
                    for text in message_texts(item) {
                        output.push_str(&self.text_chunk(&text));
                    }
                    self.text_deltas.insert(item_id.clone());
                }
                if !self.refusal_deltas.contains(&item_id) {
                    for refusal in message_refusals(item) {
                        output.push_str(&self.refusal_chunk(&refusal));
                    }
                    self.refusal_deltas.insert(item_id);
                }
            }
            "reasoning" => {
                let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
                self.report_encrypted(output_index, item, ctx);
                if !self.reasoning_deltas.contains(&item_id) {
                    let text = reasoning_text(item);
                    if !text.is_empty() {
                        output.push_str(&self.reasoning_chunk(&text, ctx));
                    }
                    self.reasoning_deltas.insert(item_id);
                }
            }
            "function_call" => {
                let emitted = if let Some(tool) = self.tools.get_mut(&output_index)
                    && !tool.dropped
                    && !tool.emitted_arguments
                {
                    let arguments = get_string(item, "arguments", "/item", ctx)?
                        .unwrap_or_else(|| tool.arguments.clone());
                    if arguments.is_empty() {
                        None
                    } else {
                        tool.arguments = arguments;
                        tool.emitted_arguments = true;
                        Some(tool.index)
                    }
                } else {
                    None
                };
                if let Some(index) = emitted
                    && let Some(tool) = self.tools.get(&output_index)
                {
                    output.push_str(&self.tool_arguments_chunk(index, &tool.arguments));
                }
            }
            _ => {}
        }
        Ok(output)
    }

    fn handle_content_part(
        &mut self,
        map: &Map<String, Value>,
        done: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let item_id = get_string(map, "item_id", "", ctx)?.unwrap_or_default();
        let part = get_object(map, "part", "", ctx)?
            .ok_or_else(|| ctx.invalid("/part", "missing content part"))?;
        let kind = required_string(part, "type", "/part", ctx)?;
        let mut output = String::new();
        match kind.as_str() {
            "output_text" => {
                report_text_metadata(part, ctx);
                if !done {
                    let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
                    if content_index > 0 && self.reported_multipart.insert(item_id.clone()) {
                        ctx.losses.approximated(
                            "/content",
                            "multiple Responses text parts were concatenated into one OpenAI string; block boundaries were dropped",
                            None,
                        );
                    }
                }
                let text = get_string(part, "text", "/part", ctx)?.unwrap_or_default();
                if !text.is_empty() && !self.text_deltas.contains(&item_id) {
                    output.push_str(&self.text_chunk(&text));
                    if done {
                        self.text_deltas.insert(item_id);
                    }
                }
            }
            "refusal" => {
                let refusal = get_string(part, "refusal", "/part", ctx)?.unwrap_or_default();
                if !refusal.is_empty() && !self.refusal_deltas.contains(&item_id) {
                    output.push_str(&self.refusal_chunk(&refusal));
                    if done {
                        self.refusal_deltas.insert(item_id);
                    }
                }
            }
            _ => {}
        }
        Ok(output)
    }

    fn tool_arguments(&mut self, output_index: u64, delta: &str) -> String {
        let Some((index, dropped)) = self
            .tools
            .get(&output_index)
            .map(|tool| (tool.index, tool.dropped))
        else {
            return String::new();
        };
        if dropped {
            return String::new();
        }
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments.push_str(delta);
            tool.emitted_arguments = true;
        }
        self.tool_arguments_chunk(index, delta)
    }

    fn tool_arguments_done(&mut self, output_index: u64, arguments: &str) -> String {
        let Some((index, dropped, emitted)) = self
            .tools
            .get(&output_index)
            .map(|tool| (tool.index, tool.dropped, tool.emitted_arguments))
        else {
            return String::new();
        };
        if dropped || emitted || arguments.is_empty() {
            return String::new();
        }
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments = arguments.to_owned();
            tool.emitted_arguments = true;
        }
        self.tool_arguments_chunk(index, arguments)
    }

    fn handle_response_end(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        if self.stopped {
            return Ok(String::new());
        }
        if let Some(error) = failed_error(map) {
            let value = json!({"error": Value::Object(error.clone())});
            let error = super::super::error::decode(&value, ctx)?;
            let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(data_frame(&rendered.to_string()));
        }
        let response = get_object(map, "response", "", ctx)?
            .ok_or_else(|| ctx.invalid("/response", "missing response object"))?;
        report_stream_response_fields(response, ctx);
        let status = get_string(response, "status", "/response", ctx)?;
        let incomplete_reason = match get_object(response, "incomplete_details", "/response", ctx)?
        {
            Some(details) => get_string(details, "reason", "/response/incomplete_details", ctx)?,
            None => None,
        };
        if let Some(tier) = get_string(response, "service_tier", "/response", ctx)? {
            self.service_tier = crate::convert::openai_chat::response::parse_service_tier(
                &tier,
                "/response/service_tier",
                ctx,
            )
            .map(|tier| service_tier_to_chat(tier, "/response/service_tier", ctx).to_owned());
        }
        if let Some(usage) = get_object(response, "usage", "/response", ctx)? {
            self.usage = decode_usage(usage, "/response/usage", ctx)?;
        }
        self.stop = Some(stop_from_response(
            status.as_deref(),
            incomplete_reason.as_deref(),
            self.has_tools,
            "/response",
            ctx,
        ));
        Ok(self.finish_stream(ctx))
    }

    fn require_started(&self, ctx: &Ctx<'_>) -> Result<(), Error> {
        if self.started {
            Ok(())
        } else {
            Err(ctx.invalid(
                "",
                "Responses stream event arrived before `response.created`",
            ))
        }
    }

    fn report_encrypted(
        &mut self,
        output_index: u64,
        item: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> bool {
        let Some(encrypted) = item
            .get("encrypted_content")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        if self.reported_encrypted.insert(output_index) {
            ctx.losses.dropped(
                "/item/encrypted_content",
                "OpenAI Chat Completions has no thinking signature field",
                Some(&Value::String(encrypted.to_owned())),
            );
        }
        true
    }

    fn chunk_with(&self, delta: Value, finish_reason: Value, usage: Option<Value>) -> String {
        let mut chunk = Map::new();
        chunk.insert("id".into(), Value::String(self.id.clone()));
        chunk.insert(
            "object".into(),
            Value::String("chat.completion.chunk".into()),
        );
        chunk.insert("created".into(), Value::Number(self.created.into()));
        chunk.insert("model".into(), Value::String(self.model.clone()));
        let choices = if delta.is_null() && finish_reason.is_null() && usage.is_some() {
            Value::Array(Vec::new())
        } else {
            json!([{
                "index": 0,
                "delta": if delta.is_null() {
                    Value::Object(Map::new())
                } else {
                    delta
                },
                "logprobs": Value::Null,
                "finish_reason": finish_reason
            }])
        };
        chunk.insert("choices".into(), choices);
        if let Some(tier) = &self.service_tier {
            chunk.insert("service_tier".into(), Value::String(tier.clone()));
        }
        if let Some(usage) = usage {
            chunk.insert("usage".into(), usage);
        } else if self.stream_usage == StreamUsage::Include {
            chunk.insert("usage".into(), Value::Null);
        }
        data_frame(&serde_json::to_string(&Value::Object(chunk)).unwrap_or_default())
    }

    fn role_chunk(&self) -> String {
        self.chunk_with(
            json!({"role": "assistant", "content": ""}),
            Value::Null,
            None,
        )
    }

    fn text_chunk(&self, text: &str) -> String {
        self.chunk_with(json!({"content": text}), Value::Null, None)
    }

    fn refusal_chunk(&self, refusal: &str) -> String {
        self.chunk_with(json!({"refusal": refusal}), Value::Null, None)
    }

    fn reasoning_chunk(&self, text: &str, ctx: &mut Ctx<'_>) -> String {
        let Some(field) = thinking_field(ctx.options) else {
            ctx.losses.dropped(
                "/output",
                "Responses reasoning was discarded because the OpenAI reasoning field is disabled",
                None,
            );
            return String::new();
        };
        if !matches!(ctx.options.thinking, crate::ThinkingField::Drop) {
            ctx.losses.approximated(
                "/output",
                format!("reasoning was preserved in the non-standard OpenAI `{field}` field"),
                None,
            );
        }
        let mut delta = Map::new();
        delta.insert(field.into(), Value::String(text.to_owned()));
        self.chunk_with(Value::Object(delta), Value::Null, None)
    }

    fn tool_chunk(&self, index: u64, id: &str, name: &str, arguments: &str) -> String {
        self.chunk_with(
            json!({
                "tool_calls": [{
                    "index": index,
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments}
                }]
            }),
            Value::Null,
            None,
        )
    }

    fn tool_arguments_chunk(&self, index: u64, arguments: &str) -> String {
        self.chunk_with(
            json!({
                "tool_calls": [{
                    "index": index,
                    "function": {"arguments": arguments}
                }]
            }),
            Value::Null,
            None,
        )
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> String {
        let mut output = String::new();
        let tool_calls = self.tools.values().any(|tool| !tool.dropped);
        let pending: Vec<u64> = self
            .tools
            .values()
            .filter(|tool| !tool.dropped && !tool.emitted_arguments)
            .map(|tool| tool.index)
            .collect();
        for index in pending {
            output.push_str(&self.tool_arguments_chunk(index, "{}"));
        }
        for tool in self.tools.values_mut() {
            if !tool.dropped {
                tool.emitted_arguments = true;
            }
        }
        let stop = match &self.stop {
            Some(stop) => stop.clone(),
            None => {
                ctx.losses.synthesized(
                    "/status",
                    "Responses stream ended without a final response; `stop` was synthesized",
                    None,
                );
                if tool_calls {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                }
            }
        };
        let finish_reason = stop_to_openai(&stop, "/status", ctx).to_owned();
        output.push_str(&self.chunk_with(Value::Null, Value::String(finish_reason), None));
        if self.stream_usage == StreamUsage::Include {
            if self.usage.is_empty() {
                ctx.losses.synthesized(
                    "/usage",
                    "Responses stream contained no usage; OpenAI usage was omitted",
                    None,
                );
            } else {
                let usage =
                    crate::convert::openai_chat::response::encode_usage(&self.usage, "/usage", ctx);
                let usage_chunk = self.chunk_with(Value::Null, Value::Null, Some(usage));
                output.push_str(&usage_chunk);
            }
        }
        output.push_str(&data_frame("[DONE]"));
        self.stopped = true;
        output
    }
}

fn message_texts(item: &Map<String, Value>) -> Vec<String> {
    let mut texts = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for part in content {
            if let Some(part) = part.as_object()
                && part.get("type").and_then(Value::as_str) == Some("output_text")
                && let Some(text) = part.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                texts.push(text.to_owned());
            }
        }
    }
    texts
}

fn message_refusals(item: &Map<String, Value>) -> Vec<String> {
    let mut refusals = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for part in content {
            if let Some(part) = part.as_object()
                && part.get("type").and_then(Value::as_str) == Some("refusal")
                && let Some(refusal) = part.get("refusal").and_then(Value::as_str)
                && !refusal.is_empty()
            {
                refusals.push(refusal.to_owned());
            }
        }
    }
    refusals
}

fn reasoning_text(item: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    for field in ["content", "summary"] {
        if let Some(items) = item.get(field).and_then(Value::as_array) {
            for part in items {
                if let Some(part) = part.as_object()
                    && let Some(text) = part.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    parts.push(text.to_owned());
                }
            }
        }
    }
    parts.join("\n")
}

impl SseTranscoder for ResponsesToOpenAi {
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
                    format: Format::OpenAiResponses,
                    source,
                });
            }
        };
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiResponses,
            Format::OpenAiChatCompletions,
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
        self.stream_usage = options.stream_usage;
        if !self.started {
            return Err(Error::InvalidSse(
                "Responses stream ended before `response.created`".into(),
            ));
        }
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiResponses,
            Format::OpenAiChatCompletions,
            options,
        );
        let result = self.finish_stream(&mut ctx);
        self.merge_ctx(ctx);
        Ok(result)
    }

    fn losses(&self) -> &[Loss] {
        self.losses.as_slice()
    }

    fn take_losses(&mut self) -> Vec<Loss> {
        self.losses.take()
    }
}

// ---------------------------------------------------------------------------
// Responses -> Anthropic Messages
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveKind {
    Text,
    Thinking,
}

struct ActiveBlock {
    output_index: u64,
    kind: ActiveKind,
    index: u64,
    signature: Option<String>,
}

struct AnthropicTool {
    id: String,
    name: String,
    arguments: String,
    prefilled: bool,
    emitted_arguments: bool,
    emitted_block: bool,
    custom: bool,
    dropped: bool,
}

pub(crate) struct ResponsesToAnthropic {
    losses: LossCollector,
    started: bool,
    stopped: bool,
    id: String,
    model: String,
    created: i64,
    service_tier: Option<ServiceTier>,
    usage: Usage,
    stop: Option<StopReason>,
    has_tools: bool,
    active: Option<ActiveBlock>,
    next_block: u64,
    tools: BTreeMap<u64, AnthropicTool>,
    reasoning_encrypted: BTreeMap<u64, String>,
    reasoning_parts: BTreeMap<u64, u64>,
    reported_reasoning_parts: HashSet<u64>,
    text_deltas: HashSet<String>,
    refusal_deltas: HashSet<String>,
    reasoning_deltas: HashSet<String>,
    reported_refusal: bool,
    reported_custom: bool,
    reported_summary: bool,
    reported_unknown_event: bool,
}

impl ResponsesToAnthropic {
    pub(crate) fn new() -> Self {
        Self {
            losses: LossCollector::default(),
            started: false,
            stopped: false,
            id: String::new(),
            model: String::new(),
            created: 0,
            service_tier: None,
            usage: Usage::default(),
            stop: None,
            has_tools: false,
            active: None,
            next_block: 0,
            tools: BTreeMap::new(),
            reasoning_encrypted: BTreeMap::new(),
            reasoning_parts: BTreeMap::new(),
            reported_reasoning_parts: HashSet::new(),
            text_deltas: HashSet::new(),
            refusal_deltas: HashSet::new(),
            reasoning_deltas: HashSet::new(),
            reported_refusal: false,
            reported_custom: false,
            reported_summary: false,
            reported_unknown_event: false,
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
        let map = as_object(value, "", ctx)?;
        let kind = map
            .get("type")
            .and_then(Value::as_str)
            .or(event_name)
            .unwrap_or_default();
        match kind {
            "response.created" | "response.in_progress" | "response.queued" => {
                self.handle_response_start(map, ctx)
            }
            "response.output_item.added" => self.handle_item_added(map, ctx),
            "response.output_item.done" => self.handle_item_done(map, ctx),
            "response.content_part.added" => self.handle_content_part(map, false, ctx),
            "response.content_part.done" => self.handle_content_part(map, true, ctx),
            "response.output_text.delta" => {
                self.require_started(ctx)?;
                report_text_metadata(map, ctx);
                let item_id = required_string(map, "item_id", "", ctx)?;
                let delta = required_string(map, "delta", "", ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                self.text_deltas.insert(item_id);
                let mut output = self.ensure_text_block(output_index, ctx);
                output.push_str(&self.content_delta("text_delta", json!({"text": delta})));
                Ok(output)
            }
            "response.output_text.done" => {
                self.require_started(ctx)?;
                report_text_metadata(map, ctx);
                let item_id = required_string(map, "item_id", "", ctx)?;
                if self.text_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
                if text.is_empty() {
                    return Ok(String::new());
                }
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let mut output = self.ensure_text_block(output_index, ctx);
                output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                Ok(output)
            }
            "response.refusal.delta" | "response.refusal.done" => {
                self.require_started(ctx)?;
                let item_id = required_string(map, "item_id", "", ctx)?;
                let done = kind.ends_with(".done");
                if done && self.refusal_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let text = if done {
                    get_string(map, "refusal", "", ctx)?.unwrap_or_default()
                } else {
                    required_string(map, "delta", "", ctx)?
                };
                self.refusal_deltas.insert(item_id);
                if !self.reported_refusal {
                    ctx.losses.approximated(
                        "/output",
                        "Responses refusal content is streamed as Anthropic text",
                        None,
                    );
                    self.reported_refusal = true;
                }
                if text.is_empty() {
                    return Ok(String::new());
                }
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let mut output = self.ensure_text_block(output_index, ctx);
                output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                Ok(output)
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.require_started(ctx)?;
                if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
                    self.reported_summary = true;
                    ctx.losses.approximated(
                        "/output",
                        "Responses reasoning summary was mapped to Anthropic thinking text; the summary/content distinction is lost",
                        None,
                    );
                }
                let item_id = required_string(map, "item_id", "", ctx)?;
                let delta = required_string(map, "delta", "", ctx)?;
                self.reasoning_deltas.insert(item_id);
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let mut output = self.ensure_thinking_block(output_index, ctx);
                output.push_str(&self.content_delta("thinking_delta", json!({"thinking": delta})));
                Ok(output)
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                self.require_started(ctx)?;
                if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
                    self.reported_summary = true;
                    ctx.losses.approximated(
                        "/output",
                        "Responses reasoning summary was mapped to Anthropic thinking text; the summary/content distinction is lost",
                        None,
                    );
                }
                let item_id = required_string(map, "item_id", "", ctx)?;
                if self.reasoning_deltas.contains(&item_id) {
                    return Ok(String::new());
                }
                let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
                if text.is_empty() {
                    return Ok(String::new());
                }
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let mut output = self.ensure_thinking_block(output_index, ctx);
                output.push_str(&self.content_delta("thinking_delta", json!({"thinking": text})));
                Ok(output)
            }
            "response.reasoning_summary_part.added" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let parts = self.reasoning_parts.entry(output_index).or_insert(0);
                *parts += 1;
                if *parts > 1 && self.reported_reasoning_parts.insert(output_index) {
                    ctx.losses.approximated(
                        "/output",
                        "multiple Responses reasoning summary parts were concatenated into one Anthropic thinking block",
                        None,
                    );
                }
                Ok(String::new())
            }
            "response.reasoning_summary_part.done" => Ok(String::new()),
            "response.function_call_arguments.delta" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?
                    .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
                let delta = required_string(map, "delta", "", ctx)?;
                self.handle_tool_arguments(output_index, &delta, ctx)
            }
            "response.function_call_arguments.done" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?
                    .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
                let arguments = get_string(map, "arguments", "", ctx)?.unwrap_or_default();
                self.finish_tool_arguments(output_index, &arguments)
            }
            "response.custom_tool_call_input.delta" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let delta = required_string(map, "delta", "", ctx)?;
                if let Some(tool) = self.tools.get_mut(&output_index) {
                    tool.arguments.push_str(&delta);
                }
                Ok(String::new())
            }
            "response.custom_tool_call_input.done" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
                let input = get_string(map, "input", "", ctx)?.unwrap_or_default();
                if let Some(tool) = self.tools.get_mut(&output_index)
                    && tool.arguments.is_empty()
                {
                    tool.arguments = input;
                }
                Ok(String::new())
            }
            "response.output_text.annotation.added" => {
                self.require_started(ctx)?;
                ctx.losses.dropped(
                    "/annotation",
                    "OpenAI Chat Completions has no citations",
                    map.get("annotation"),
                );
                Ok(String::new())
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.handle_response_end(map, ctx)
            }
            "error" => {
                let error = error_body_from_event(map, ctx)?;
                let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
                self.stopped = true;
                Ok(event_frame("error", &rendered.to_string()))
            }
            other => {
                if !self.reported_unknown_event {
                    self.reported_unknown_event = true;
                    ctx.losses.dropped(
                        "/events",
                        format!("unknown Responses stream event `{other}`"),
                        Some(value),
                    );
                }
                Ok(String::new())
            }
        }
    }

    fn require_started(&self, ctx: &Ctx<'_>) -> Result<(), Error> {
        if self.started {
            Ok(())
        } else {
            Err(ctx.invalid(
                "",
                "Responses stream event arrived before `response.created`",
            ))
        }
    }

    fn handle_response_start(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.started {
            return Ok(String::new());
        }
        let response = get_object(map, "response", "", ctx)?;
        if let Some(response) = response {
            report_stream_response_fields(response, ctx);
            self.id = get_string(response, "id", "", ctx)?.unwrap_or_default();
            self.model = get_string(response, "model", "", ctx)?.unwrap_or_default();
            self.created = crate::util::get_i64(response, "created_at", "", ctx)?
                .unwrap_or_else(|| ctx.options.timestamp_now());
            if let Some(tier) = get_string(response, "service_tier", "", ctx)? {
                self.service_tier = crate::convert::openai_chat::response::parse_service_tier(
                    &tier,
                    "/response/service_tier",
                    ctx,
                );
            }
            if let Some(usage) = get_object(response, "usage", "", ctx)? {
                self.usage = decode_usage(usage, "/response/usage", ctx)?;
            }
        } else {
            self.created = ctx.options.timestamp_now();
            ctx.losses.synthesized(
                "/created_at",
                "Responses stream produced content before `response.created`; a creation timestamp was synthesized",
                None,
            );
        }
        if self.usage.input_tokens.is_none() {
            ctx.losses.synthesized(
                "/message/usage/input_tokens",
                "Responses stream did not report input token usage at message start; 0 was emitted",
                None,
            );
        }
        self.started = true;
        let mut usage = message_start_usage(&self.usage);
        if let Some(tier) = self.service_tier
            && let Some(map) = usage.as_object_mut()
        {
            map.insert(
                "service_tier".into(),
                Value::String(
                    service_tier_to_anthropic_response(tier, "/service_tier", ctx).into(),
                ),
            );
        }
        Ok(event_frame(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.id,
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
        ))
    }

    fn handle_item_added(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let kind = required_string(item, "type", "/item", ctx)?;
        match kind.as_str() {
            "function_call" | "custom_tool_call" => {
                let call_id = get_string(item, "call_id", "/item", ctx)?.unwrap_or_default();
                let name = get_string(item, "name", "/item", ctx)?.unwrap_or_default();
                let custom = kind == "custom_tool_call";
                if call_id.is_empty() || name.is_empty() {
                    self.tools.insert(
                        output_index,
                        AnthropicTool {
                            id: String::new(),
                            name: String::new(),
                            arguments: String::new(),
                            prefilled: false,
                            emitted_arguments: false,
                            emitted_block: false,
                            custom,
                            dropped: true,
                        },
                    );
                    ctx.losses.dropped(
                        "/item",
                        "streamed tool call did not carry both a call id and a name; it was dropped",
                        Some(&Value::Object(item.clone())),
                    );
                    return Ok(String::new());
                }
                self.has_tools = true;
                if custom && !self.reported_custom {
                    ctx.losses.approximated(
                        "/output",
                        "Responses custom tool calls are streamed as Anthropic tool_use blocks with the raw input wrapped in an `input` object",
                        None,
                    );
                    self.reported_custom = true;
                }
                let id = match crate::util::sanitized_anthropic_tool_id(&call_id) {
                    Some(sanitized) => {
                        ctx.losses.invalid(
                            "/item/call_id",
                            "tool id does not match the Anthropic `^[a-zA-Z0-9_-]+$` pattern; a deterministic sanitized id was synthesized",
                            Some(&Value::String(call_id.clone())),
                        );
                        sanitized
                    }
                    None => call_id.clone(),
                };
                for field in ["caller", "namespace"] {
                    if let Some(value) = item.get(field).filter(|value| !value.is_null()) {
                        ctx.losses.dropped(
                            join_path("/item", field),
                            format!("Anthropic tool calls have no `{field}` field"),
                            Some(value),
                        );
                    }
                }
                let arguments = get_string(item, "arguments", "/item", ctx)?.unwrap_or_default();
                let input = get_string(item, "input", "/item", ctx)?.unwrap_or_default();
                let prefilled = if custom {
                    !input.is_empty()
                } else {
                    !arguments.is_empty()
                };
                self.tools.insert(
                    output_index,
                    AnthropicTool {
                        id,
                        name,
                        arguments: if custom { input } else { arguments },
                        prefilled,
                        emitted_arguments: false,
                        emitted_block: false,
                        custom,
                        dropped: false,
                    },
                );
                Ok(String::new())
            }
            "reasoning" => {
                if let Some(encrypted) = get_string(item, "encrypted_content", "/item", ctx)?
                    && !encrypted.is_empty()
                {
                    self.reasoning_encrypted.insert(output_index, encrypted);
                }
                Ok(String::new())
            }
            _ => Ok(String::new()),
        }
    }

    fn handle_item_done(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let kind = required_string(item, "type", "/item", ctx)?;
        let mut output = String::new();
        match kind.as_str() {
            "message" => {
                if let Some(phase) = get_string(item, "phase", "/item", ctx)? {
                    ctx.losses.dropped(
                        "/item/phase",
                        format!(
                            "Responses message phase `{phase}` has no representation in Anthropic Messages"
                        ),
                        item.get("phase"),
                    );
                }
                let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
                if !self.text_deltas.contains(&item_id) {
                    for text in message_texts(item) {
                        output.push_str(&self.ensure_text_block(output_index, ctx));
                        output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                    }
                    self.text_deltas.insert(item_id.clone());
                }
                if !self.refusal_deltas.contains(&item_id) {
                    for refusal in message_refusals(item) {
                        output.push_str(&self.ensure_text_block(output_index, ctx));
                        output
                            .push_str(&self.content_delta("text_delta", json!({"text": refusal})));
                    }
                    self.refusal_deltas.insert(item_id);
                }
                if let Some(active) = self.active.as_ref()
                    && active.output_index == output_index
                    && active.kind == ActiveKind::Text
                {
                    output.push_str(&self.close_active(ctx));
                }
            }
            "reasoning" => {
                let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
                let encrypted = get_string(item, "encrypted_content", "/item", ctx)?
                    .or_else(|| self.reasoning_encrypted.remove(&output_index));
                if !self.reasoning_deltas.contains(&item_id) {
                    let text = reasoning_text(item);
                    if !text.is_empty() {
                        output.push_str(&self.ensure_thinking_block(output_index, ctx));
                        output.push_str(
                            &self.content_delta("thinking_delta", json!({"thinking": text})),
                        );
                    }
                    self.reasoning_deltas.insert(item_id);
                }
                if let Some(active) = self.active.as_mut()
                    && active.output_index == output_index
                    && active.kind == ActiveKind::Thinking
                {
                    active.signature = encrypted.clone();
                    output.push_str(&self.close_active(ctx));
                } else if let Some(encrypted) = encrypted {
                    output.push_str(&self.ensure_thinking_block(output_index, ctx));
                    if let Some(active) = self.active.as_mut() {
                        active.signature = Some(encrypted);
                    }
                    output.push_str(&self.close_active(ctx));
                }
            }
            "function_call" | "custom_tool_call" => {
                if let Some(tool) = self.tools.get_mut(&output_index)
                    && !tool.dropped
                {
                    if let Some(arguments) = get_string(item, "arguments", "/item", ctx)?
                        && !arguments.is_empty()
                    {
                        tool.arguments = arguments;
                    }
                    if tool.custom
                        && let Some(input) = get_string(item, "input", "/item", ctx)?
                        && !input.is_empty()
                    {
                        tool.arguments = input;
                    }
                    output.push_str(&self.finish_tool(output_index, ctx));
                }
            }
            _ => {}
        }
        Ok(output)
    }

    fn handle_content_part(
        &mut self,
        map: &Map<String, Value>,
        done: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let item_id = get_string(map, "item_id", "", ctx)?.unwrap_or_default();
        let part = get_object(map, "part", "", ctx)?
            .ok_or_else(|| ctx.invalid("/part", "missing content part"))?;
        let kind = required_string(part, "type", "/part", ctx)?;
        let mut output = String::new();
        match kind.as_str() {
            "output_text" => {
                report_text_metadata(part, ctx);
                let text = get_string(part, "text", "/part", ctx)?.unwrap_or_default();
                if !text.is_empty() && !self.text_deltas.contains(&item_id) {
                    output.push_str(&self.ensure_text_block(output_index, ctx));
                    output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                }
                if done {
                    self.text_deltas.insert(item_id);
                    if let Some(active) = self.active.as_ref()
                        && active.output_index == output_index
                        && active.kind == ActiveKind::Text
                    {
                        output.push_str(&self.close_active(ctx));
                    }
                }
            }
            "refusal" => {
                let refusal = get_string(part, "refusal", "/part", ctx)?.unwrap_or_default();
                if !refusal.is_empty() && !self.refusal_deltas.contains(&item_id) {
                    output.push_str(&self.ensure_text_block(output_index, ctx));
                    output.push_str(&self.content_delta("text_delta", json!({"text": refusal})));
                }
                if done {
                    self.refusal_deltas.insert(item_id);
                    if let Some(active) = self.active.as_ref()
                        && active.output_index == output_index
                        && active.kind == ActiveKind::Text
                    {
                        output.push_str(&self.close_active(ctx));
                    }
                }
            }
            "reasoning_text" => {
                // The thinking block stays open until `output_item.done`, which
                // carries `encrypted_content` (the Anthropic signature).
            }
            _ => {}
        }
        Ok(output)
    }

    fn handle_tool_arguments(
        &mut self,
        output_index: u64,
        delta: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let Some(tool) = self.tools.get_mut(&output_index) else {
            return Ok(String::new());
        };
        if tool.dropped || tool.custom {
            return Ok(String::new());
        }
        if tool.prefilled {
            ctx.losses.dropped(
                "/output",
                "tool input was already present on the item; the argument delta was ignored",
                None,
            );
            return Ok(String::new());
        }
        tool.arguments.push_str(delta);
        // Argument deltas for parallel Responses items may interleave. Anthropic
        // has one active content block at a time, so buffer the arguments and
        // emit the complete tool block when the item is done.
        Ok(String::new())
    }

    fn finish_tool_arguments(
        &mut self,
        output_index: u64,
        arguments: &str,
    ) -> Result<String, Error> {
        if let Some(tool) = self.tools.get_mut(&output_index)
            && !tool.dropped
            && !tool.emitted_arguments
            && !arguments.is_empty()
        {
            tool.arguments = arguments.to_owned();
        }
        Ok(String::new())
    }

    fn finish_tool(&mut self, output_index: u64, ctx: &mut Ctx<'_>) -> String {
        let Some(tool) = self.tools.get(&output_index) else {
            return String::new();
        };
        if tool.dropped || tool.emitted_block {
            return String::new();
        }
        let custom = tool.custom;
        let id = tool.id.clone();
        let name = tool.name.clone();
        let arguments = tool.arguments.clone();
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.emitted_block = true;
            tool.emitted_arguments = true;
        }
        let mut output = self.close_active(ctx);
        let index = self.next_block;
        self.next_block += 1;
        output.push_str(&event_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": {}
                }
            })
            .to_string(),
        ));
        let full_arguments = if custom {
            serde_json::to_string(&json!({"input": arguments})).unwrap_or_else(|_| "{}".into())
        } else if arguments.is_empty() {
            "{}".to_owned()
        } else {
            arguments
        };
        output.push_str(&event_frame(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": full_arguments
                }
            })
            .to_string(),
        ));
        output.push_str(&event_frame(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": index}).to_string(),
        ));
        output
    }

    fn ensure_text_block(&mut self, output_index: u64, ctx: &mut Ctx<'_>) -> String {
        if let Some(active) = self.active.as_ref()
            && active.output_index == output_index
            && active.kind == ActiveKind::Text
        {
            return String::new();
        }
        let mut output = self.close_active(ctx);
        let index = self.next_block;
        self.next_block += 1;
        output.push_str(&event_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {"type": "text", "text": ""}
            })
            .to_string(),
        ));
        self.active = Some(ActiveBlock {
            output_index,
            kind: ActiveKind::Text,
            index,
            signature: None,
        });
        output
    }

    fn ensure_thinking_block(&mut self, output_index: u64, ctx: &mut Ctx<'_>) -> String {
        if let Some(active) = self.active.as_ref()
            && active.output_index == output_index
            && active.kind == ActiveKind::Thinking
        {
            return String::new();
        }
        let mut output = self.close_active(ctx);
        let index = self.next_block;
        self.next_block += 1;
        output.push_str(&event_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {"type": "thinking", "thinking": "", "signature": ""}
            })
            .to_string(),
        ));
        self.active = Some(ActiveBlock {
            output_index,
            kind: ActiveKind::Thinking,
            index,
            signature: None,
        });
        output
    }

    fn close_active(&mut self, ctx: &mut Ctx<'_>) -> String {
        let Some(active) = self.active.take() else {
            return String::new();
        };
        let mut output = String::new();
        match active.kind {
            ActiveKind::Thinking => {
                let signature = active.signature.unwrap_or_else(|| {
                    ctx.losses.synthesized(
                        "/output",
                        "Responses reasoning has no encrypted content; an empty Anthropic signature was emitted",
                        None,
                    );
                    String::new()
                });
                output.push_str(&event_frame(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": active.index,
                        "delta": {"type": "signature_delta", "signature": signature}
                    })
                    .to_string(),
                ));
            }
            ActiveKind::Text => {}
        }
        output.push_str(&event_frame(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": active.index}).to_string(),
        ));
        output
    }

    fn content_delta(&mut self, kind: &str, delta: Value) -> String {
        let Some(active) = self.active.as_ref() else {
            return String::new();
        };
        let matched = match kind {
            "thinking_delta" => active.kind == ActiveKind::Thinking,
            _ => active.kind == ActiveKind::Text,
        };
        if !matched {
            return String::new();
        }
        let index = active.index;
        let mut delta = delta;
        if let Some(map) = delta.as_object_mut() {
            map.insert("type".into(), Value::String(kind.into()));
        }
        event_frame(
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": delta
            })
            .to_string(),
        )
    }

    fn handle_response_end(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        if self.stopped {
            return Ok(String::new());
        }
        if let Some(error) = failed_error(map) {
            let value = json!({"error": Value::Object(error.clone())});
            let error = super::super::error::decode(&value, ctx)?;
            let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(event_frame("error", &rendered.to_string()));
        }
        let response = get_object(map, "response", "", ctx)?
            .ok_or_else(|| ctx.invalid("/response", "missing response object"))?;
        report_stream_response_fields(response, ctx);
        let status = get_string(response, "status", "/response", ctx)?;
        let incomplete_reason = match get_object(response, "incomplete_details", "/response", ctx)?
        {
            Some(details) => get_string(details, "reason", "/response/incomplete_details", ctx)?,
            None => None,
        };
        if let Some(usage) = get_object(response, "usage", "/response", ctx)? {
            self.usage = decode_usage(usage, "/response/usage", ctx)?;
        }
        if let Some(tier) = get_string(response, "service_tier", "/response", ctx)? {
            self.service_tier = crate::convert::openai_chat::response::parse_service_tier(
                &tier,
                "/response/service_tier",
                ctx,
            );
        }
        self.stop = Some(stop_from_response(
            status.as_deref(),
            incomplete_reason.as_deref(),
            self.has_tools,
            "/response",
            ctx,
        ));
        Ok(self.finish_stream(ctx))
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> String {
        let mut output = String::new();
        if self.usage.is_empty() {
            ctx.losses.synthesized(
                "/response/usage",
                "Responses stream contained no usage; zero Anthropic usage was emitted",
                None,
            );
        }
        if self.active.is_some() {
            output.push_str(&self.close_active(ctx));
        }
        let pending_tools: Vec<u64> = self
            .tools
            .iter()
            .filter(|(_, tool)| !tool.dropped && !tool.emitted_block)
            .map(|(output_index, _)| *output_index)
            .collect();
        for output_index in pending_tools {
            output.push_str(&self.finish_tool(output_index, ctx));
        }
        let stop = match &self.stop {
            Some(stop) => stop.clone(),
            None => {
                ctx.losses.synthesized(
                    "/status",
                    "Responses stream ended without a final response; `end_turn` was synthesized",
                    None,
                );
                if self.has_tools {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                }
            }
        };
        let mut usage = anthropic_delta_usage(&self.usage, ctx);
        if let Some(tier) = self.service_tier
            && let Some(map) = usage.as_object_mut()
        {
            map.insert(
                "service_tier".into(),
                Value::String(
                    service_tier_to_anthropic_response(tier, "/service_tier", ctx).into(),
                ),
            );
        }
        output.push_str(&event_frame(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": stop_to_anthropic(&stop, "/status", ctx),
                    "stop_sequence": Value::Null
                },
                "usage": usage
            })
            .to_string(),
        ));
        output.push_str(&event_frame(
            "message_stop",
            &json!({"type": "message_stop"}).to_string(),
        ));
        self.stopped = true;
        output
    }
}

impl SseTranscoder for ResponsesToAnthropic {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        let value: Value = match serde_json::from_str(&event.data) {
            Ok(value) => value,
            Err(source) => {
                return Err(Error::Json {
                    direction: Direction::Output,
                    format: Format::OpenAiResponses,
                    source,
                });
            }
        };
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiResponses,
            Format::AnthropicMessages,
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
        if !self.started {
            return Err(Error::InvalidSse(
                "Responses stream ended before `response.created`".into(),
            ));
        }
        let mut ctx = Ctx::new(
            Direction::Output,
            Format::OpenAiResponses,
            Format::AnthropicMessages,
            options,
        );
        let result = self.finish_stream(&mut ctx);
        self.merge_ctx(ctx);
        Ok(result)
    }

    fn losses(&self) -> &[Loss] {
        self.losses.as_slice()
    }

    fn take_losses(&mut self) -> Vec<Loss> {
        self.losses.take()
    }
}
