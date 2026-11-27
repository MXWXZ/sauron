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

use super::super::response::{
    decode_tool_usage, decode_usage, report_stream_response_fields, stop_from_response,
};
use super::state::{LateDelta, ResponsesStreamState};

fn response_error(value: &Map<String, Value>) -> Option<&Value> {
    value.get("error").filter(|error| error.is_object())
}

/// Report event-envelope fields that the target stream cannot represent. The
/// documented Responses event schemas are closed; anything else is provider
/// extension data and must not disappear silently.
fn report_event_fields(kind: &str, map: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    let known: &[&str] = match kind {
        "response.created"
        | "response.in_progress"
        | "response.queued"
        | "response.completed"
        | "response.incomplete"
        | "response.failed" => &["type", "response", "sequence_number"],
        "response.output_item.added" | "response.output_item.done" => {
            &["type", "output_index", "item", "sequence_number"]
        }
        "response.content_part.added" | "response.content_part.done" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "part",
            "sequence_number",
        ],
        "response.output_text.delta" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "delta",
            "logprobs",
            "sequence_number",
        ],
        "response.output_text.done" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "text",
            "logprobs",
            "sequence_number",
        ],
        "response.refusal.delta" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "delta",
            "sequence_number",
        ],
        "response.refusal.done" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "refusal",
            "sequence_number",
        ],
        "response.audio.delta" | "response.audio.transcript.delta" => {
            &["type", "delta", "sequence_number"]
        }
        "response.audio.done" | "response.audio.transcript.done" => &["type", "sequence_number"],
        "response.reasoning_summary_text.delta" => &[
            "type",
            "item_id",
            "output_index",
            "summary_index",
            "delta",
            "sequence_number",
        ],
        "response.reasoning_summary_text.done" => &[
            "type",
            "item_id",
            "output_index",
            "summary_index",
            "text",
            "sequence_number",
        ],
        "response.reasoning_text.delta" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "delta",
            "sequence_number",
        ],
        "response.reasoning_text.done" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "text",
            "sequence_number",
        ],
        "response.reasoning_summary_part.added" | "response.reasoning_summary_part.done" => &[
            "type",
            "item_id",
            "output_index",
            "summary_index",
            "part",
            "status",
            "sequence_number",
        ],
        "response.function_call_arguments.delta" => &[
            "type",
            "item_id",
            "output_index",
            "delta",
            "sequence_number",
        ],
        "response.function_call_arguments.done" => &[
            "type",
            "item_id",
            "output_index",
            "arguments",
            "sequence_number",
        ],
        "response.custom_tool_call_input.delta" => &[
            "type",
            "item_id",
            "output_index",
            "delta",
            "sequence_number",
        ],
        "response.custom_tool_call_input.done" => &[
            "type",
            "item_id",
            "output_index",
            "input",
            "sequence_number",
        ],
        "response.output_text.annotation.added" => &[
            "type",
            "item_id",
            "output_index",
            "content_index",
            "annotation",
            "annotation_index",
            "sequence_number",
        ],
        "error" => &[
            "type",
            "code",
            "message",
            "param",
            "sequence_number",
            "misalignment",
        ],
        _ => return,
    };
    for (key, value) in map {
        if known.contains(&key.as_str()) || key == "obfuscation" || value.is_null() {
            continue;
        }
        let target = ctx.to;
        ctx.losses.dropped(
            join_path("", key),
            format!("field `{key}` has no representation in {target}"),
            Some(value),
        );
    }
}

fn logprobs_have_bytes(entries: &[Value]) -> bool {
    entries.iter().any(|entry| {
        entry.get("bytes").is_some_and(Value::is_array)
            || entry
                .get("top_logprobs")
                .and_then(Value::as_array)
                .is_some_and(|tops| {
                    tops.iter()
                        .any(|top| top.get("bytes").is_some_and(Value::is_array))
                })
    })
}

/// Fold a Responses tool-call `namespace` into a flat target tool name.
fn fold_tool_namespace(
    item: &Map<String, Value>,
    name: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    let Some(value) = item.get("namespace").filter(|value| !value.is_null()) else {
        return name.to_owned();
    };
    match value.as_str() {
        Some(namespace) => {
            ctx.losses.approximated(
                join_path(path, "namespace"),
                "tool call namespace was folded into the tool name for a target without namespaces",
                Some(value),
            );
            format!("{namespace}__{name}")
        }
        None => {
            ctx.losses.dropped(
                join_path(path, "namespace"),
                "tool call `namespace` must be a string",
                Some(value),
            );
            name.to_owned()
        }
    }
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
    let kind = match &code {
        Some(code) => {
            ctx.losses.approximated(
                "/code",
                "Responses error event has no error type; its code was used as the error type",
                Some(&Value::String(code.clone())),
            );
            code.clone()
        }
        None => {
            ctx.losses.synthesized(
                "/error/type",
                "Responses error event had no `code`; `api_error` was synthesized",
                None,
            );
            "api_error".into()
        }
    };
    let type_source_path = if code.as_deref().is_some_and(|code| !code.is_empty()) {
        "/code"
    } else {
        "/error/type"
    };
    Ok(ErrorBody {
        kind,
        message,
        code,
        param,
        request_id: None,
        type_source_path: type_source_path.into(),
        code_source_path: "/code".into(),
        param_source_path: "/param".into(),
        misalignment_source_path: "/misalignment".into(),
        misalignment: map
            .get("misalignment")
            .filter(|value| !value.is_null())
            .cloned(),
        dialect: crate::ir::ErrorDialect::OpenAi,
    })
}

/// Rebase error-decoding losses that point into a synthetic wrapper so they
/// resolve against the actual event (for example `/response/error/type`).
fn rebase_error_losses(ctx: &mut Ctx<'_>, start: usize, base: &str) {
    let mut losses = ctx.losses.take();
    for loss in losses.iter_mut().skip(start) {
        if loss.path == "/error" || loss.path.starts_with("/error/") {
            loss.path = format!("{base}{}", loss.path);
        }
    }
    ctx.losses.merge(losses);
}

fn resolve_stream_identity(
    parts: &mut ResponsesStreamState,
    output_index: u64,
    item_id: String,
    ctx: &mut Ctx<'_>,
) -> (u64, String) {
    let raw_output_index = output_index;
    let (output_index, item_id, mismatch) = parts.resolve_identity(output_index, &item_id);
    if mismatch {
        ctx.losses.approximated(
            format!("/output/{raw_output_index}"),
            "Responses stream item identity changed between events; events were reconciled by item identity",
            None,
        );
    }
    (output_index, item_id)
}

fn report_text_metadata(map: &Map<String, Value>, path: &str, ctx: &mut Ctx<'_>) {
    if let Some(value) = map.get("annotations").filter(|value| !value.is_null()) {
        match value.as_array() {
            Some(items) if !items.is_empty() => ctx.losses.dropped(
                join_path(path, "annotations"),
                "the target protocol has no Responses text annotations",
                Some(value),
            ),
            Some(_) => {}
            None => ctx.losses.invalid(
                join_path(path, "annotations"),
                "annotations must be an array; the value was dropped",
                Some(value),
            ),
        }
    }
    if let Some(value) = map.get("logprobs").filter(|value| !value.is_null()) {
        match value.as_array() {
            Some(items) if ctx.to == Format::AnthropicMessages && !items.is_empty() => {
                ctx.losses.dropped(
                    join_path(path, "logprobs"),
                    "Anthropic Messages streaming has no text logprobs",
                    Some(value),
                );
            }
            Some(_) => {}
            None => ctx.losses.invalid(
                join_path(path, "logprobs"),
                "logprobs must be an array; the value was dropped",
                Some(value),
            ),
        }
    }
}

/// Report extension fields on Responses output items that the transcoder only
/// partially models.
fn report_item_fields(item: &Map<String, Value>, kind: &str, ctx: &mut Ctx<'_>) {
    let known: &[&str] = match kind {
        "message" => &["id", "type", "role", "content", "status", "phase"],
        "reasoning" => &[
            "id",
            "type",
            "summary",
            "content",
            "encrypted_content",
            "status",
        ],
        "function_call" => &[
            "id",
            "type",
            "call_id",
            "name",
            "arguments",
            "namespace",
            "caller",
            "async",
            "status",
        ],
        // Chat drops the whole item with its fields; only the Anthropic target
        // represents it, so extension fields need individual losses there.
        "custom_tool_call" if ctx.to == Format::AnthropicMessages => &[
            "id",
            "type",
            "call_id",
            "name",
            "input",
            "namespace",
            "caller",
            "async",
        ],
        _ => return,
    };
    ctx.unknown_fields(item, known, "/item");
    if kind == "reasoning" {
        for field in ["content", "summary"] {
            let Some(parts) = item.get(field).and_then(Value::as_array) else {
                continue;
            };
            let default_kind = if field == "summary" {
                "summary_text"
            } else {
                "reasoning_text"
            };
            for (index, part) in parts.iter().enumerate() {
                let path = format!("/item/{field}/{index}");
                if let Some(part) = part.as_object() {
                    let part_kind = part
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or(default_kind);
                    report_part_fields(part, part_kind, &path, ctx);
                } else {
                    ctx.losses.invalid(
                        &path,
                        "Responses reasoning part is not an object; it was dropped",
                        Some(part),
                    );
                }
            }
        }
    }
}

/// Report extension fields on Responses content parts.
fn report_part_fields(part: &Map<String, Value>, kind: &str, path: &str, ctx: &mut Ctx<'_>) {
    let known: &[&str] = match kind {
        "output_text" => &["type", "text", "annotations", "logprobs"],
        "refusal" => &["type", "refusal"],
        "reasoning_text" | "summary_text" => &["type", "text"],
        _ => {
            ctx.losses.dropped(
                path,
                format!(
                    "Responses content part `{kind}` has no representation in {}",
                    ctx.to
                ),
                Some(&Value::Object(part.clone())),
            );
            return;
        }
    };
    ctx.unknown_fields(part, known, path);
}

/// Report the Responses output item id that the target stream cannot carry.
fn report_item_id_drop(item: &Map<String, Value>, output_index: u64, ctx: &mut Ctx<'_>) {
    if let Some(id) = item.get("id").filter(|id| !id.is_null()) {
        ctx.losses.dropped(
            format!("/output/{output_index}/id"),
            format!(
                "Responses output item id has no representation in {}",
                ctx.to
            ),
            Some(id),
        );
    }
}

fn report_reasoning_part_fields(map: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(part) = map.get("part").and_then(Value::as_object) {
        let kind = part
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("summary_text");
        report_part_fields(part, kind, "/part", ctx);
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
    if let Some(tool_use) =
        crate::convert::anthropic_messages::response::encode_server_tool_use(usage, ctx)
    {
        map.insert("server_tool_use".into(), tool_use);
    }
    Value::Object(map)
}

struct ChatToolState {
    index: u64,
    arguments: String,
    emitted_arguments: bool,
    arguments_done: bool,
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
    moderation: Option<Value>,
    usage: Usage,
    stop: Option<StopReason>,
    has_tools: bool,
    tools: BTreeMap<u64, ChatToolState>,
    next_tool: u64,
    parts: ResponsesStreamState,
    reported_items: HashSet<u64>,
    reported_encrypted: HashSet<u64>,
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
            moderation: None,
            usage: Usage::default(),
            stop: None,
            has_tools: false,
            tools: BTreeMap::new(),
            next_tool: 0,
            parts: ResponsesStreamState::default(),
            reported_items: HashSet::new(),
            reported_encrypted: HashSet::new(),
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
        report_event_fields(kind, map, ctx);
        match kind {
            "response.created" | "response.in_progress" | "response.queued" => {
                self.handle_response_start(map, ctx)
            }
            "response.output_item.added" => self.handle_item_added(map, ctx),
            "response.output_item.done" => self.handle_item_done(map, false, ctx),
            "response.content_part.added" => self.handle_content_part(map, false, ctx),
            "response.content_part.done" => self.handle_content_part(map, true, ctx),
            "response.output_text.delta" => self.handle_text_delta(map, ctx),
            "response.output_text.done" => self.handle_text_done(map, ctx),
            "response.refusal.delta" => self.handle_refusal_delta(map, ctx),
            "response.refusal.done" => self.handle_refusal_done(map, ctx),
            "response.audio.delta" => self.handle_audio_delta(map, ctx),
            "response.audio.transcript.delta" => self.handle_audio_transcript_delta(map, ctx),
            "response.audio.done" | "response.audio.transcript.done" => Ok(String::new()),
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.handle_reasoning_delta(map, kind, ctx)
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                self.handle_reasoning_done(map, kind, ctx)
            }
            "response.reasoning_summary_part.added" | "response.reasoning_summary_part.done" => {
                report_reasoning_part_fields(map, ctx);
                Ok(String::new())
            }
            "response.function_call_arguments.delta" => {
                self.require_started(ctx)?;
                let output_index = get_u64(map, "output_index", "", ctx)?
                    .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
                let delta = required_string(map, "delta", "", ctx)?;
                Ok(self.tool_arguments(output_index, &delta, ctx))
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
                if let Some((error, losses)) = crate::decode_error_any(
                    Direction::Output,
                    Format::OpenAiResponses,
                    Format::OpenAiChatCompletions,
                    value,
                    ctx.options,
                )? {
                    ctx.losses.merge(losses);
                    let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
                    self.stopped = true;
                    Ok(data_frame(&rendered.to_string()))
                } else {
                    let error = error_body_from_event(map, ctx)?;
                    let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
                    self.stopped = true;
                    Ok(data_frame(&rendered.to_string()))
                }
            }
            other => {
                if let Some(item_type) = map.get("item").and_then(|item| item.get("type")) {
                    if !self.reported_unknown_item {
                        self.reported_unknown_item = true;
                        ctx.losses.dropped(
                            "/type",
                            format!(
                                "Responses stream events for `{item_type}` items are not supported"
                            ),
                            None,
                        );
                    }
                } else if !self.reported_unknown_event {
                    self.reported_unknown_event = true;
                    ctx.losses.dropped(
                        "/type",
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
            self.created = match crate::util::get_i64_lossy(response, "created_at", "", ctx)? {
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
            decode_tool_usage(response, "/response", &mut self.usage, ctx)?;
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

    fn handle_text_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        report_text_metadata(map, "", ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let delta = required_string(map, "delta", "", ctx)?;
        let logprobs = text_logprobs(map);
        match self
            .parts
            .push_text(&item_id, output_index, content_index, &delta)
        {
            LateDelta::Emitted => {}
            LateDelta::Duplicate => return Ok(String::new()),
            LateDelta::Dropped => {
                ctx.losses.approximated(
                    "/delta",
                    "text delta arrived after a completed snapshot and was ignored; the snapshot was treated as authoritative",
                    Some(&Value::String(delta)),
                );
                return Ok(String::new());
            }
        }
        if !logprobs.is_empty() {
            self.parts
                .mark_logprobs(&item_id, output_index, content_index);
            if logprobs_have_bytes(&logprobs) {
                self.parts
                    .mark_logprobs_bytes(&item_id, output_index, content_index);
            }
        }
        Ok(self.text_chunk_with_logprobs(&delta, &logprobs, ctx))
    }

    fn handle_text_done(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        report_text_metadata(map, "", ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
        let logprobs = text_logprobs(map);
        let logprobs_path = "/logprobs".to_owned();
        match self
            .parts
            .snapshot_text(&item_id, output_index, content_index, &text)
        {
            super::state::Snapshot::Same => {
                if !logprobs.is_empty() {
                    if !self
                        .parts
                        .logprobs_delivered(&item_id, output_index, content_index)
                    {
                        ctx.losses.dropped(
                            &logprobs_path,
                            "logprobs arrived after the text was already streamed without logprobs; they were dropped",
                            Some(&Value::Array(logprobs)),
                        );
                    } else if logprobs_have_bytes(&logprobs)
                        && !self.parts.logprobs_bytes_delivered(
                            &item_id,
                            output_index,
                            content_index,
                        )
                    {
                        ctx.losses.dropped(
                            &logprobs_path,
                            "logprob bytes arrived only in the terminal snapshot after Chat chunks were emitted; they were dropped",
                            Some(&Value::Array(logprobs)),
                        );
                    }
                }
                Ok(String::new())
            }
            super::state::Snapshot::Missing => {
                if text.is_empty() {
                    if !logprobs.is_empty() {
                        ctx.losses.dropped(
                            &logprobs_path,
                            "logprobs arrived without text content; they were dropped",
                            Some(&Value::Array(logprobs)),
                        );
                    }
                    Ok(String::new())
                } else {
                    if !logprobs.is_empty() {
                        self.parts
                            .mark_logprobs(&item_id, output_index, content_index);
                    }
                    Ok(self.text_chunk_with_logprobs(&text, &logprobs, ctx))
                }
            }
            super::state::Snapshot::Suffix(suffix) => {
                if !logprobs.is_empty()
                    && !self
                        .parts
                        .logprobs_delivered(&item_id, output_index, content_index)
                {
                    ctx.losses.dropped(
                        &logprobs_path,
                        "logprobs arrived after the text prefix was already streamed without logprobs; they were dropped",
                        Some(&Value::Array(logprobs)),
                    );
                }
                Ok(if suffix.is_empty() {
                    String::new()
                } else {
                    self.text_chunk_with_logprobs(&suffix, &[], ctx)
                })
            }
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/{content_index}"),
                    "text snapshot disagrees with the streamed deltas; the streamed text was kept",
                    None,
                );
                Ok(String::new())
            }
        }
    }

    fn handle_refusal_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let delta = required_string(map, "delta", "", ctx)?;
        match self
            .parts
            .push_refusal(&item_id, output_index, content_index, &delta)
        {
            LateDelta::Emitted => Ok(self.refusal_chunk(&delta)),
            LateDelta::Duplicate => Ok(String::new()),
            LateDelta::Dropped => {
                ctx.losses.approximated(
                    "/delta",
                    "refusal delta arrived after a completed snapshot and was ignored; the snapshot was treated as authoritative",
                    Some(&Value::String(delta)),
                );
                Ok(String::new())
            }
        }
    }

    fn handle_refusal_done(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let refusal = get_string(map, "refusal", "", ctx)?.unwrap_or_default();
        match self
            .parts
            .snapshot_refusal(&item_id, output_index, content_index, &refusal)
        {
            super::state::Snapshot::Same => Ok(String::new()),
            super::state::Snapshot::Missing => Ok(if refusal.is_empty() {
                String::new()
            } else {
                self.refusal_chunk(&refusal)
            }),
            super::state::Snapshot::Suffix(suffix) => Ok(if suffix.is_empty() {
                String::new()
            } else {
                self.refusal_chunk(&suffix)
            }),
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/{content_index}"),
                    "refusal snapshot disagrees with the streamed deltas; the streamed refusal was kept",
                    None,
                );
                Ok(String::new())
            }
        }
    }

    fn handle_audio_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let delta = required_string(map, "delta", "", ctx)?;
        Ok(self.audio_chunk(json!({"data": delta})))
    }

    fn handle_audio_transcript_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let delta = required_string(map, "delta", "", ctx)?;
        Ok(self.audio_chunk(json!({"transcript": delta})))
    }

    fn report_reasoning_summary(&mut self, kind: &str, ctx: &mut Ctx<'_>) {
        if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
            self.reported_summary = true;
            ctx.losses.approximated(
                "/output",
                "Responses reasoning summary was mapped to raw reasoning text; the summary/content distinction is lost",
                None,
            );
        }
    }

    fn handle_reasoning_delta(
        &mut self,
        map: &Map<String, Value>,
        kind: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        self.report_reasoning_summary(kind, ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let delta = required_string(map, "delta", "", ctx)?;
        let boundary = self.parts.note_reasoning_item(&item_id, output_index);
        if boundary {
            ctx.losses.approximated(
                "/output",
                "multiple Responses reasoning items were concatenated into one OpenAI reasoning field; item boundaries were dropped",
                None,
            );
        }
        self.parts.push_reasoning(&item_id, output_index, &delta);
        Ok(self.reasoning_chunk(
            &if boundary {
                format!("\n{delta}")
            } else {
                delta
            },
            ctx,
        ))
    }

    fn handle_reasoning_done(
        &mut self,
        map: &Map<String, Value>,
        kind: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        self.report_reasoning_summary(kind, ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
        match self.parts.snapshot_reasoning(&item_id, output_index, &text) {
            super::state::Snapshot::Same => Ok(String::new()),
            super::state::Snapshot::Missing => {
                let boundary = self.parts.note_reasoning_item(&item_id, output_index);
                if boundary {
                    ctx.losses.approximated(
                        "/output",
                        "multiple Responses reasoning items were concatenated into one OpenAI reasoning field; item boundaries were dropped",
                        None,
                    );
                }
                Ok(if text.is_empty() {
                    String::new()
                } else {
                    self.reasoning_chunk(&if boundary { format!("\n{text}") } else { text }, ctx)
                })
            }
            super::state::Snapshot::Suffix(suffix) => Ok(if suffix.is_empty() {
                String::new()
            } else {
                self.reasoning_chunk(&suffix, ctx)
            }),
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/0"),
                    "reasoning snapshot disagrees with the streamed deltas; the streamed reasoning was kept",
                    None,
                );
                Ok(String::new())
            }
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
        let raw_output_index = output_index;
        report_item_id_drop(item, raw_output_index, ctx);
        let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
        let (output_index, _item_id, mismatch) =
            self.parts.resolve_identity(output_index, &item_id);
        if mismatch {
            ctx.losses.approximated(
                format!("/output/{raw_output_index}"),
                "Responses stream item identity changed between events; events were reconciled by item identity",
                None,
            );
        }
        if !self.parts.note_added_item(output_index) {
            return Ok(String::new());
        }
        let kind = required_string(item, "type", "/item", ctx)?;
        report_item_fields(item, &kind, ctx);
        match kind.as_str() {
            "message" => {
                if self.parts.note_message_item(output_index) {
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
            "custom_tool_call" => {
                ctx.losses.dropped(
                    "/output",
                    "streamed custom tool calls have no OpenAI Chat Completions stream representation",
                    Some(&Value::Object(item.clone())),
                );
                Ok(String::new())
            }
            "function_call" => {
                if self.tools.contains_key(&output_index) {
                    // A complete `output_item.done` already recovered this
                    // call; a late `added` event must not duplicate it.
                    return Ok(String::new());
                }
                if let Some(value) = item.get("async").filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        "/item/async",
                        "OpenAI Chat Completions tool calls have no `async` field",
                        Some(value),
                    );
                }
                let call_id = get_string(item, "call_id", "/item", ctx)?.unwrap_or_default();
                let name = get_string(item, "name", "/item", ctx)?.unwrap_or_default();
                if call_id.is_empty() || name.is_empty() {
                    self.tools.insert(
                        output_index,
                        ChatToolState {
                            index: self.next_tool,
                            arguments: String::new(),
                            emitted_arguments: false,
                            arguments_done: false,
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
                let name = fold_tool_namespace(item, &name, "/item", ctx);
                let name =
                    crate::util::sanitize_openai_chat_function_name(&name, "/item/name", ctx);
                if let Some(value) = item.get("caller").filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        "/item/caller",
                        "OpenAI Chat Completions tool calls have no `caller` field",
                        Some(value),
                    );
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
                        arguments_done: false,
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
            other => {
                if self.reported_items.insert(output_index) {
                    ctx.losses.dropped(
                        "/item",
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
        reconcile: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let raw_output_index = output_index;
        report_item_id_drop(item, raw_output_index, ctx);
        let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
        let (output_index, item_id, mismatch) = self.parts.resolve_identity(output_index, &item_id);
        if mismatch {
            ctx.losses.approximated(
                format!("/output/{raw_output_index}"),
                "Responses stream item identity changed between events; events were reconciled by item identity",
                None,
            );
        }
        if !reconcile && self.parts.done_item_seen(output_index, &item_id) {
            return Ok(String::new());
        }
        if !self.parts.done_item_seen(output_index, &item_id) {
            self.parts.note_done_item(output_index, &item_id);
        }
        let kind = required_string(item, "type", "/item", ctx)?;
        report_item_fields(item, &kind, ctx);
        let mut output = String::new();
        match kind.as_str() {
            "message" => {
                output.push_str(&self.handle_done_message(item, &item_id, output_index, ctx)?);
            }
            "reasoning" => {
                output.push_str(&self.handle_done_reasoning(item, &item_id, output_index, ctx)?);
            }
            "function_call" => {
                output.push_str(&self.handle_done_function_call(item, output_index, ctx)?);
            }
            "custom_tool_call" => {
                ctx.losses.dropped(
                    "/output",
                    "streamed custom tool calls have no OpenAI Chat Completions stream representation",
                    Some(&Value::Object(item.clone())),
                );
            }
            _ => {}
        }
        Ok(output)
    }

    fn handle_done_message(
        &mut self,
        item: &Map<String, Value>,
        item_id: &str,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        if self.parts.note_message_item(output_index) {
            ctx.losses.approximated(
                "/output",
                "multiple Responses message items were concatenated into one OpenAI message; item boundaries were dropped",
                None,
            );
        }
        if let Some(phase) = get_string(item, "phase", "/item", ctx)? {
            ctx.losses.dropped(
                "/item/phase",
                format!(
                    "Responses message phase `{phase}` has no representation in OpenAI Chat Completions"
                ),
                item.get("phase"),
            );
        }
        if let Some(content) = item.get("content").and_then(Value::as_array) {
            for (part_index, part) in content.iter().enumerate() {
                if let Some(part) = part.as_object() {
                    let part_path = format!("/item/content/{part_index}");
                    report_text_metadata(part, &part_path, ctx);
                    if let Some(kind) = part.get("type").and_then(Value::as_str) {
                        report_part_fields(part, kind, &part_path, ctx);
                    }
                }
            }
        }
        let texts = message_texts(item);
        for (content_index, _, _) in &texts {
            if self
                .parts
                .note_multipart(item_id, output_index, *content_index)
            {
                ctx.losses.approximated(
                    "/content",
                    "multiple Responses text parts were concatenated into one OpenAI string; block boundaries were dropped",
                    None,
                );
            }
        }
        for (content_index, text, logprobs) in texts {
            let logprobs_path = format!("/item/content/{content_index}/logprobs");
            match self
                .parts
                .snapshot_text(item_id, output_index, content_index, &text)
            {
                super::state::Snapshot::Same => {
                    if !logprobs.is_empty() {
                        if !self
                            .parts
                            .logprobs_delivered(item_id, output_index, content_index)
                        {
                            ctx.losses.dropped(
                                &logprobs_path,
                                "logprobs arrived after the text was already streamed without logprobs; they were dropped",
                                Some(&Value::Array(logprobs)),
                            );
                        } else if logprobs_have_bytes(&logprobs)
                            && !self.parts.logprobs_bytes_delivered(
                                item_id,
                                output_index,
                                content_index,
                            )
                        {
                            ctx.losses.dropped(
                                &logprobs_path,
                                "logprob bytes arrived only in the terminal snapshot after Chat chunks were emitted; they were dropped",
                                Some(&Value::Array(logprobs)),
                            );
                        }
                    }
                }
                super::state::Snapshot::Missing => {
                    if !text.is_empty() {
                        if !logprobs.is_empty() {
                            self.parts
                                .mark_logprobs(item_id, output_index, content_index);
                        }
                        output.push_str(&self.text_chunk_with_logprobs(&text, &logprobs, ctx));
                    } else if !logprobs.is_empty() {
                        ctx.losses.dropped(
                            &logprobs_path,
                            "logprobs arrived without text content; they were dropped",
                            Some(&Value::Array(logprobs)),
                        );
                    }
                }
                super::state::Snapshot::Suffix(suffix) => {
                    if !logprobs.is_empty()
                        && !self
                            .parts
                            .logprobs_delivered(item_id, output_index, content_index)
                    {
                        ctx.losses.dropped(
                            &logprobs_path,
                            "logprobs arrived after the text prefix was already streamed without logprobs; they were dropped",
                            Some(&Value::Array(logprobs)),
                        );
                    }
                    if !suffix.is_empty() {
                        output.push_str(&self.text_chunk_with_logprobs(&suffix, &[], ctx));
                    }
                }
                super::state::Snapshot::Conflict => ctx.losses.approximated(
                    format!("/output/{output_index}/content/{content_index}"),
                    "text snapshot disagrees with the streamed deltas; the streamed text was kept",
                    None,
                ),
            }
        }
        for (content_index, refusal) in message_refusals(item) {
            match self
                .parts
                .snapshot_refusal(item_id, output_index, content_index, &refusal)
            {
                super::state::Snapshot::Same => {}
                super::state::Snapshot::Missing => {
                    if !refusal.is_empty() {
                        output.push_str(&self.refusal_chunk(&refusal));
                    }
                }
                super::state::Snapshot::Suffix(suffix) => {
                    if !suffix.is_empty() {
                        output.push_str(&self.refusal_chunk(&suffix));
                    }
                }
                super::state::Snapshot::Conflict => ctx.losses.approximated(
                    format!("/output/{output_index}/content/{content_index}"),
                    "refusal snapshot disagrees with the streamed deltas; the streamed refusal was kept",
                    None,
                ),
            }
        }
        Ok(output)
    }

    fn handle_done_reasoning(
        &mut self,
        item: &Map<String, Value>,
        item_id: &str,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.report_encrypted(output_index, item, ctx);
        report_reasoning_snapshot_metadata(item, output_index, ctx);
        let text = reasoning_text(item);
        let mut output = String::new();
        match self
            .parts
            .snapshot_reasoning(item_id, output_index, &text)
        {
            super::state::Snapshot::Same => {}
            super::state::Snapshot::Missing => {
                let boundary = self.parts.note_reasoning_item(item_id, output_index);
                if boundary {
                    ctx.losses.approximated(
                        "/output",
                        "multiple Responses reasoning items were concatenated into one OpenAI reasoning field; item boundaries were dropped",
                        None,
                    );
                }
                if !text.is_empty() {
                    output.push_str(&self.reasoning_chunk(
                        &if boundary {
                            format!("\n{text}")
                        } else {
                            text
                        },
                        ctx,
                    ));
                }
            }
            super::state::Snapshot::Suffix(suffix) => {
                if !suffix.is_empty() {
                    output.push_str(&self.reasoning_chunk(&suffix, ctx));
                }
            }
            super::state::Snapshot::Conflict => ctx.losses.approximated(
                format!("/output/{output_index}/content/0"),
                "reasoning snapshot disagrees with the streamed deltas; the streamed reasoning was kept",
                None,
            ),
        }
        Ok(output)
    }

    fn handle_done_function_call(
        &mut self,
        item: &Map<String, Value>,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        if let Some(value) = item.get("async").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                "/item/async",
                "OpenAI Chat Completions tool calls have no `async` field",
                Some(value),
            );
        }
        if !self.tools.contains_key(&output_index) {
            // A complete call can arrive only as `output_item.done` (for
            // example in a truncated stream without `added` events). Recover it
            // from the terminal item instead of dropping it silently.
            let call_id = get_string(item, "call_id", "/item", ctx)?.unwrap_or_default();
            let name = get_string(item, "name", "/item", ctx)?.unwrap_or_default();
            if call_id.is_empty() || name.is_empty() {
                ctx.losses.dropped(
                    format!("/output/{output_index}"),
                    "streamed function call did not carry both a call id and a name; it was dropped",
                    Some(&Value::Object(item.clone())),
                );
                return Ok(output);
            }
            if let Some(value) = item.get("caller").filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    format!("/output/{output_index}/caller"),
                    "Responses tool call field `caller` has no OpenAI representation",
                    Some(value),
                );
            }
            let name = fold_tool_namespace(item, &name, &format!("/output/{output_index}"), ctx);
            let name = crate::util::sanitize_openai_chat_function_name(&name, "/item/name", ctx);
            let arguments = get_string(item, "arguments", "/item", ctx)?.unwrap_or_default();
            let index = self.next_tool;
            self.next_tool += 1;
            self.has_tools = true;
            let emitted_arguments = !arguments.is_empty();
            self.tools.insert(
                output_index,
                ChatToolState {
                    index,
                    arguments: arguments.clone(),
                    emitted_arguments,
                    arguments_done: true,
                    dropped: false,
                },
            );
            output.push_str(&self.tool_chunk(index, &call_id, &name, &arguments));
            return Ok(output);
        }
        let Some((index, dropped, emitted, accumulated)) =
            self.tools.get(&output_index).map(|tool| {
                (
                    tool.index,
                    tool.dropped,
                    tool.emitted_arguments,
                    tool.arguments.clone(),
                )
            })
        else {
            return Ok(output);
        };
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments_done = true;
        }
        if !dropped {
            if let Some(value) = item.get("namespace").filter(|value| !value.is_null()) {
                ctx.losses.approximated(
                    format!("/output/{output_index}/namespace"),
                    "tool call namespace arrived after the streamed name was emitted; it was ignored",
                    Some(value),
                );
            }
            if let Some(value) = item.get("caller").filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    format!("/output/{output_index}/caller"),
                    "Responses tool call field `caller` has no OpenAI representation",
                    Some(value),
                );
            }
            let terminal = get_string(item, "arguments", "/item", ctx)?.unwrap_or_default();
            if !emitted {
                if !terminal.is_empty() {
                    if let Some(tool) = self.tools.get_mut(&output_index) {
                        tool.arguments = terminal.clone();
                        tool.emitted_arguments = true;
                    }
                    output.push_str(&self.tool_arguments_chunk(index, &terminal));
                }
            } else if !terminal.is_empty() && terminal != accumulated {
                if terminal.starts_with(&accumulated) {
                    let suffix = terminal[accumulated.len()..].to_owned();
                    if !suffix.is_empty() {
                        if let Some(tool) = self.tools.get_mut(&output_index) {
                            tool.arguments = terminal;
                        }
                        output.push_str(&self.tool_arguments_chunk(index, &suffix));
                    }
                } else {
                    ctx.losses.invalid(
                        format!("/output/{output_index}/arguments"),
                        "terminal tool arguments do not extend the streamed prefix; the streamed prefix was kept",
                        Some(&Value::String(terminal)),
                    );
                }
            }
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
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or(0);
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let part = get_object(map, "part", "", ctx)?
            .ok_or_else(|| ctx.invalid("/part", "missing content part"))?;
        let kind = required_string(part, "type", "/part", ctx)?;
        report_part_fields(part, &kind, "/part", ctx);
        let mut output = String::new();
        match kind.as_str() {
            "output_text" => {
                report_text_metadata(part, "/part", ctx);
                if self
                    .parts
                    .note_multipart(&item_id, output_index, content_index)
                {
                    ctx.losses.approximated(
                        "/content",
                        "multiple Responses text parts were concatenated into one OpenAI string; block boundaries were dropped",
                        None,
                    );
                }
                let text = get_string(part, "text", "/part", ctx)?.unwrap_or_default();
                let logprobs = text_logprobs(part);
                let logprobs_path = "/part/logprobs".to_owned();
                let _ = done;
                match self
                    .parts
                    .snapshot_text(&item_id, output_index, content_index, &text)
                {
                    super::state::Snapshot::Same => {
                        if !logprobs.is_empty()
                            && !self
                                .parts
                                .logprobs_delivered(&item_id, output_index, content_index)
                        {
                            ctx.losses.dropped(
                                &logprobs_path,
                                "logprobs arrived after the text was already streamed without logprobs; they were dropped",
                                Some(&Value::Array(logprobs)),
                            );
                        }
                    }
                    super::state::Snapshot::Missing => {
                        if !text.is_empty() {
                            if !logprobs.is_empty() {
                                self.parts.mark_logprobs(
                                    &item_id,
                                    output_index,
                                    content_index,
                                );
                            }
                            output.push_str(&self.text_chunk_with_logprobs(&text, &logprobs, ctx));
                        } else if !logprobs.is_empty() {
                            ctx.losses.dropped(
                                &logprobs_path,
                                "logprobs arrived without text content; they were dropped",
                                Some(&Value::Array(logprobs)),
                            );
                        }
                    }
                    super::state::Snapshot::Suffix(suffix) => {
                        if !logprobs.is_empty()
                            && !self
                                .parts
                                .logprobs_delivered(&item_id, output_index, content_index)
                        {
                            ctx.losses.dropped(
                                &logprobs_path,
                                "logprobs arrived after the text prefix was already streamed without logprobs; they were dropped",
                                Some(&Value::Array(logprobs)),
                            );
                        }
                        if !suffix.is_empty() {
                            output.push_str(&self.text_chunk_with_logprobs(&suffix, &[], ctx));
                        }
                    }
                    super::state::Snapshot::Conflict => ctx.losses.approximated(
                        format!("/output/{output_index}/content/{content_index}"),
                        "text snapshot disagrees with the streamed deltas; the streamed text was kept",
                        None,
                    ),
                }
            }
            "refusal" => {
                let refusal = get_string(part, "refusal", "/part", ctx)?.unwrap_or_default();
                match self
                    .parts
                    .snapshot_refusal(&item_id, output_index, content_index, &refusal)
                {
                    super::state::Snapshot::Same => {}
                    super::state::Snapshot::Missing => {
                        if !refusal.is_empty() {
                            output.push_str(&self.refusal_chunk(&refusal));
                        }
                    }
                    super::state::Snapshot::Suffix(suffix) => {
                        if !suffix.is_empty() {
                            output.push_str(&self.refusal_chunk(&suffix));
                        }
                    }
                    super::state::Snapshot::Conflict => ctx.losses.approximated(
                        format!("/output/{output_index}/content/{content_index}"),
                        "refusal snapshot disagrees with the streamed deltas; the streamed refusal was kept",
                        None,
                    ),
                }
            }
            _ => {}
        }
        Ok(output)
    }

    fn tool_arguments(&mut self, output_index: u64, delta: &str, ctx: &mut Ctx<'_>) -> String {
        let Some((index, dropped, arguments_done)) = self
            .tools
            .get(&output_index)
            .map(|tool| (tool.index, tool.dropped, tool.arguments_done))
        else {
            return String::new();
        };
        if dropped {
            return String::new();
        }
        if arguments_done {
            ctx.losses.dropped(
                format!("/output/{output_index}/arguments"),
                "tool argument delta arrived after the argument stream was closed; it was ignored",
                Some(&Value::String(delta.to_owned())),
            );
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
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments_done = true;
        }
        if dropped || emitted || arguments.is_empty() {
            return String::new();
        }
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments = arguments.to_owned();
            tool.emitted_arguments = true;
        }
        self.tool_arguments_chunk(index, arguments)
    }

    /// Replay terminal snapshot content that incremental events did not carry.
    fn replay_terminal_output(
        &mut self,
        response: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let Some(output) = response.get("output").and_then(Value::as_array) else {
            return Ok(String::new());
        };
        let mut rendered = String::new();
        for (index, item) in output.iter().enumerate() {
            let raw_output_index = index as u64;
            let raw_item_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            let (output_index, item_id, mismatch) =
                self.parts.resolve_identity(raw_output_index, raw_item_id);
            if mismatch {
                ctx.losses.approximated(
                    format!("/output/{raw_output_index}"),
                    "Responses stream item identity changed between events; events were reconciled by item identity",
                    None,
                );
            }
            if item.get("type").and_then(Value::as_str) == Some("function_call") {
                self.has_tools = true;
            }
            if !self.parts.added_item_seen(output_index)
                && !self.parts.done_item_seen(output_index, &item_id)
            {
                if let Some(max) = self.parts.max_output_index()
                    && output_index < max
                {
                    ctx.losses.reordered(
                        format!("/output/{output_index}"),
                        "terminal snapshot item was replayed after higher-index streamed items; the source output order was changed",
                    );
                }
                let event = json!({"output_index": output_index, "item": item});
                let event = as_object(&event, "", ctx)?;
                rendered.push_str(&self.handle_item_added(event, ctx)?);
            }
            let reconcile = self.parts.done_item_seen(output_index, &item_id);
            let event = json!({"output_index": output_index, "item": item});
            let event = as_object(&event, "", ctx)?;
            rendered.push_str(&self.handle_item_done(event, reconcile, ctx)?);
        }
        Ok(rendered)
    }

    fn handle_response_end(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if let Some(error) = failed_error(map) {
            if let Some(response) = map.get("response").and_then(Value::as_object) {
                report_stream_response_fields(response, ctx);
                crate::convert::openai_responses::response::report_failed_response_fields(
                    response,
                    "/response",
                    ctx,
                );
            }
            let start = ctx.losses.as_slice().len();
            let value = json!({"error": Value::Object(error.clone())});
            let mut error = super::super::error::decode(&value, ctx)?;
            error.rebase_source_paths("/response");
            rebase_error_losses(ctx, start, "/response");
            let rendered = crate::convert::openai_chat::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(data_frame(&rendered.to_string()));
        }
        let response = get_object(map, "response", "", ctx)?
            .ok_or_else(|| ctx.invalid("/response", "missing response object"))?;
        let mut output = String::new();
        if !self.started {
            ctx.losses.synthesized(
                "/response",
                "Responses stream began at the terminal response; earlier events were absent",
                None,
            );
            self.ensure_started(Some(response), ctx)?;
            output.push_str(&self.role_chunk());
        }
        report_stream_response_fields(response, ctx);
        if let Some(value) = response.get("moderation").filter(|value| !value.is_null()) {
            self.moderation = Some(crate::convert::moderation::to_chat(
                value,
                "/response/moderation",
                ctx,
            ));
        }
        output.push_str(&self.replay_terminal_output(response, ctx)?);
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
        decode_tool_usage(response, "/response", &mut self.usage, ctx)?;
        self.stop = Some(stop_from_response(
            status.as_deref(),
            incomplete_reason.as_deref(),
            self.has_tools,
            "/response",
            ctx,
        ));
        output.push_str(&self.finish_stream(ctx));
        Ok(output)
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

    fn chunk_with(
        &self,
        delta: Value,
        finish_reason: Value,
        usage: Option<Value>,
        logprobs: Value,
    ) -> String {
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
                "logprobs": logprobs,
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
            Value::Null,
        )
    }

    fn text_chunk_with_logprobs(
        &self,
        text: &str,
        logprobs: &[Value],
        ctx: &mut Ctx<'_>,
    ) -> String {
        let logprobs = crate::convert::logprobs::to_chat(logprobs, "/logprobs", ctx);
        let logprobs = if logprobs.is_empty() {
            Value::Null
        } else {
            json!({"content": logprobs, "refusal": Value::Null})
        };
        self.chunk_with(json!({"content": text}), Value::Null, None, logprobs)
    }

    fn audio_chunk(&self, audio: Value) -> String {
        self.chunk_with(json!({"audio": audio}), Value::Null, None, Value::Null)
    }

    fn refusal_chunk(&self, refusal: &str) -> String {
        self.chunk_with(json!({"refusal": refusal}), Value::Null, None, Value::Null)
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
        self.chunk_with(Value::Object(delta), Value::Null, None, Value::Null)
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
            Value::Null,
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
            Value::Null,
        )
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> String {
        let mut output = String::new();
        if self.stop.is_none() {
            ctx.losses.synthesized(
                "/status",
                "Responses stream ended without a final response; the stream was terminated",
                None,
            );
            self.stopped = true;
            return data_frame(
                &json!({
                    "error": {
                        "type": "api_error",
                        "message": "upstream stream ended before a final response",
                        "code": "stream_truncated",
                        "param": Value::Null
                    }
                })
                .to_string(),
            );
        }
        let pending: Vec<(u64, u64, bool)> = self
            .tools
            .iter()
            .filter(|(_, tool)| !tool.dropped && !tool.emitted_arguments)
            .map(|(output_index, tool)| (*output_index, tool.index, tool.arguments.is_empty()))
            .collect();
        for (output_index, index, arguments_empty) in pending {
            if arguments_empty {
                ctx.losses.synthesized(
                    format!("/output/{output_index}/arguments"),
                    "empty tool arguments were replaced with an empty object",
                    None,
                );
            }
            output.push_str(&self.tool_arguments_chunk(index, "{}"));
        }
        for tool in self.tools.values_mut() {
            if !tool.dropped {
                tool.emitted_arguments = true;
            }
        }
        let stop = self.stop.clone().expect("checked above");
        let finish_reason = stop_to_openai(&stop, "/status", ctx).to_owned();
        if let Some(moderation) = &self.moderation {
            let mut chunk = Map::new();
            chunk.insert("id".into(), Value::String(self.id.clone()));
            chunk.insert(
                "object".into(),
                Value::String("chat.completion.chunk".into()),
            );
            chunk.insert("created".into(), Value::Number(self.created.into()));
            chunk.insert("model".into(), Value::String(self.model.clone()));
            chunk.insert("choices".into(), Value::Array(Vec::new()));
            chunk.insert("moderation".into(), moderation.clone());
            if let Some(tier) = &self.service_tier {
                chunk.insert("service_tier".into(), Value::String(tier.clone()));
            }
            if self.stream_usage == StreamUsage::Include {
                chunk.insert("usage".into(), Value::Null);
            }
            output.push_str(&data_frame(
                &serde_json::to_string(&Value::Object(chunk)).unwrap_or_default(),
            ));
        }
        output.push_str(&self.chunk_with(
            Value::Null,
            Value::String(finish_reason),
            None,
            Value::Null,
        ));
        if self.stream_usage == StreamUsage::Include {
            if self.usage.is_empty() {
                ctx.losses.synthesized(
                    "/usage",
                    "Responses stream contained no usage; a zero usage chunk was emitted because the client requested usage",
                    None,
                );
            }
            let usage =
                crate::convert::openai_chat::response::encode_usage(&self.usage, "/usage", ctx);
            output.push_str(&self.chunk_with(Value::Null, Value::Null, Some(usage), Value::Null));
        }
        output.push_str(&data_frame("[DONE]"));
        self.stopped = true;
        output
    }
}

fn text_logprobs(map: &Map<String, Value>) -> Vec<Value> {
    map.get("logprobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MessagePartKind {
    Text,
    Refusal,
}

/// Ordered message content parts with their content index and logprobs.
fn ordered_message_parts(
    item: &Map<String, Value>,
) -> Vec<(u64, MessagePartKind, String, Vec<Value>)> {
    let mut parts = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for (index, part) in content.iter().enumerate() {
            let Some(part) = part.as_object() else {
                continue;
            };
            match part.get("type").and_then(Value::as_str) {
                Some("output_text") => {
                    let text = part
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let logprobs = part
                        .get("logprobs")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    parts.push((index as u64, MessagePartKind::Text, text, logprobs));
                }
                Some("refusal") => {
                    let refusal = part
                        .get("refusal")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    parts.push((index as u64, MessagePartKind::Refusal, refusal, Vec::new()));
                }
                _ => {}
            }
        }
    }
    parts
}

fn message_texts(item: &Map<String, Value>) -> Vec<(u64, String, Vec<Value>)> {
    let mut texts = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for (index, part) in content.iter().enumerate() {
            if let Some(part) = part.as_object()
                && part.get("type").and_then(Value::as_str) == Some("output_text")
                && let Some(text) = part.get("text").and_then(Value::as_str)
            {
                let logprobs = part
                    .get("logprobs")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                texts.push((index as u64, text.to_owned(), logprobs));
            }
        }
    }
    texts
}

fn message_refusals(item: &Map<String, Value>) -> Vec<(u64, String)> {
    let mut refusals = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for (index, part) in content.iter().enumerate() {
            if let Some(part) = part.as_object()
                && part.get("type").and_then(Value::as_str) == Some("refusal")
                && let Some(refusal) = part.get("refusal").and_then(Value::as_str)
            {
                refusals.push((index as u64, refusal.to_owned()));
            }
        }
    }
    refusals
}

fn report_reasoning_snapshot_metadata(
    item: &Map<String, Value>,
    output_index: u64,
    ctx: &mut Ctx<'_>,
) {
    let has_content = item
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts.iter().any(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            })
        });
    let has_summary = item
        .get("summary")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts.iter().any(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            })
        });
    let part_count = ["content", "summary"]
        .iter()
        .filter_map(|field| item.get(*field).and_then(Value::as_array))
        .flatten()
        .filter(|part| {
            part.get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty())
        })
        .count();
    if part_count > 1 {
        ctx.losses.approximated(
            format!("/output/{output_index}/content"),
            "multiple Responses reasoning parts were joined with newlines; part boundaries were lost",
            None,
        );
    }
    match (has_content, has_summary) {
        (false, true) => ctx.losses.approximated(
            format!("/output/{output_index}/summary"),
            "Responses reasoning summary was mapped to raw reasoning text; the summary/content distinction is lost",
            None,
        ),
        (true, true) => ctx.losses.approximated(
            format!("/output/{output_index}/summary"),
            "Responses reasoning summary was appended to the reasoning content; the distinction is lost",
            None,
        ),
        _ => {}
    }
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
        let result = self.process_value(event.event.as_deref(), &value, &mut ctx);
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveKind {
    Text,
    Thinking,
}

struct ActiveBlock {
    output_index: u64,
    content_index: u64,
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
    arguments_done: bool,
    emitted_block: bool,
    custom: bool,
    caller: Option<Value>,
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
    service_tier_emitted: bool,
    usage: Usage,
    stop: Option<StopReason>,
    has_tools: bool,
    active: Option<ActiveBlock>,
    next_block: u64,
    tools: BTreeMap<u64, AnthropicTool>,
    /// Tool ids already emitted in the target stream.
    emitted_tool_ids: HashSet<String>,
    reasoning_encrypted: BTreeMap<u64, String>,
    reasoning_parts: BTreeMap<u64, u64>,
    reported_reasoning_parts: HashSet<u64>,
    parts: ResponsesStreamState,
    reported_refusal: bool,
    reported_custom: bool,
    reported_summary: bool,
    thinking_done: HashSet<u64>,
    reported_unknown_items: HashSet<u64>,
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
            service_tier_emitted: false,
            usage: Usage::default(),
            stop: None,
            has_tools: false,
            active: None,
            next_block: 0,
            tools: BTreeMap::new(),
            emitted_tool_ids: HashSet::new(),
            reasoning_encrypted: BTreeMap::new(),
            reasoning_parts: BTreeMap::new(),
            reported_reasoning_parts: HashSet::new(),
            parts: ResponsesStreamState::default(),
            reported_refusal: false,
            reported_custom: false,
            reported_summary: false,
            thinking_done: HashSet::new(),
            reported_unknown_items: HashSet::new(),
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
        report_event_fields(kind, map, ctx);
        match kind {
            "response.created" | "response.in_progress" | "response.queued" => {
                self.handle_response_start(map, ctx)
            }
            "response.output_item.added" => self.handle_item_added(map, ctx),
            "response.output_item.done" => self.handle_item_done(map, false, ctx),
            "response.content_part.added" => self.handle_content_part(map, false, ctx),
            "response.content_part.done" => self.handle_content_part(map, true, ctx),
            "response.output_text.delta" => self.handle_text_delta(map, ctx),
            "response.output_text.done" => self.handle_text_done(map, ctx),
            "response.refusal.delta" | "response.refusal.done" => {
                self.handle_refusal(map, kind, ctx)
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.handle_reasoning_delta(map, kind, ctx)
            }
            "response.reasoning_summary_text.done" | "response.reasoning_text.done" => {
                self.handle_reasoning_done(map, kind, ctx)
            }
            "response.reasoning_summary_part.added" => self.handle_reasoning_summary_part(map, ctx),
            "response.reasoning_summary_part.done" => {
                report_reasoning_part_fields(map, ctx);
                Ok(String::new())
            }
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
                    "Anthropic Messages has no URL citation annotation array",
                    map.get("annotation"),
                );
                Ok(String::new())
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.handle_response_end(map, ctx)
            }
            "error" => {
                if let Some((error, losses)) = crate::decode_error_any(
                    Direction::Output,
                    Format::OpenAiResponses,
                    Format::AnthropicMessages,
                    value,
                    ctx.options,
                )? {
                    ctx.losses.merge(losses);
                    let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
                    self.stopped = true;
                    Ok(event_frame("error", &rendered.to_string()))
                } else {
                    let error = error_body_from_event(map, ctx)?;
                    let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
                    self.stopped = true;
                    Ok(event_frame("error", &rendered.to_string()))
                }
            }
            other => {
                if !self.reported_unknown_event {
                    self.reported_unknown_event = true;
                    ctx.losses.dropped(
                        "/type",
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

    fn handle_text_delta(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        report_text_metadata(map, "", ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let delta = required_string(map, "delta", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        match self
            .parts
            .push_text(&item_id, output_index, content_index, &delta)
        {
            LateDelta::Emitted => {}
            LateDelta::Duplicate => return Ok(String::new()),
            LateDelta::Dropped => {
                ctx.losses.approximated(
                    "/delta",
                    "text delta arrived after a completed snapshot and was ignored; the snapshot was treated as authoritative",
                    Some(&Value::String(delta)),
                );
                return Ok(String::new());
            }
        }
        let mut output = self.ensure_text_block(output_index, content_index, ctx);
        output.push_str(&self.content_delta("text_delta", json!({"text": delta})));
        Ok(output)
    }

    fn handle_text_done(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        report_text_metadata(map, "", ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        match self
            .parts
            .snapshot_text(&item_id, output_index, content_index, &text)
        {
            super::state::Snapshot::Same => Ok(String::new()),
            super::state::Snapshot::Missing => {
                if text.is_empty() {
                    return Ok(String::new());
                }
                let mut output = self.ensure_text_block(output_index, content_index, ctx);
                output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                Ok(output)
            }
            super::state::Snapshot::Suffix(suffix) => {
                if suffix.is_empty() {
                    return Ok(String::new());
                }
                let mut output = self.ensure_text_block(output_index, content_index, ctx);
                output.push_str(&self.content_delta("text_delta", json!({"text": suffix})));
                Ok(output)
            }
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/{content_index}"),
                    "text snapshot disagrees with the streamed deltas; the streamed text was kept",
                    None,
                );
                Ok(String::new())
            }
        }
    }

    fn handle_refusal(
        &mut self,
        map: &Map<String, Value>,
        kind: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let item_id = required_string(map, "item_id", "", ctx)?;
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let done = kind.ends_with(".done");
        let text = if done {
            get_string(map, "refusal", "", ctx)?.unwrap_or_default()
        } else {
            required_string(map, "delta", "", ctx)?
        };
        self.report_refusal_loss(ctx);
        let emit = if done {
            match self
                .parts
                .snapshot_refusal(&item_id, output_index, content_index, &text)
            {
                super::state::Snapshot::Same => None,
                super::state::Snapshot::Missing => Some(text),
                super::state::Snapshot::Suffix(suffix) => Some(suffix),
                super::state::Snapshot::Conflict => {
                    ctx.losses.approximated(
                        format!("/output/{output_index}/content/{content_index}"),
                        "refusal snapshot disagrees with the streamed deltas; the streamed refusal was kept",
                        None,
                    );
                    None
                }
            }
        } else {
            match self
                .parts
                .push_refusal(&item_id, output_index, content_index, &text)
            {
                LateDelta::Emitted => Some(text),
                LateDelta::Duplicate => None,
                LateDelta::Dropped => {
                    ctx.losses.approximated(
                        "/delta",
                        "refusal delta arrived after a completed snapshot and was ignored; the snapshot was treated as authoritative",
                        Some(&Value::String(text.clone())),
                    );
                    None
                }
            }
        };
        if let Some(text) = emit.filter(|text| !text.is_empty()) {
            let mut output = self.ensure_text_block(output_index, content_index, ctx);
            output.push_str(&self.content_delta("text_delta", json!({"text": text})));
            Ok(output)
        } else {
            Ok(String::new())
        }
    }

    fn report_reasoning_summary(&mut self, kind: &str, ctx: &mut Ctx<'_>) {
        if kind.starts_with("response.reasoning_summary_text") && !self.reported_summary {
            self.reported_summary = true;
            ctx.losses.approximated(
                "/output",
                "Responses reasoning summary was mapped to Anthropic thinking text; the summary/content distinction is lost",
                None,
            );
        }
    }

    fn handle_reasoning_delta(
        &mut self,
        map: &Map<String, Value>,
        kind: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        self.report_reasoning_summary(kind, ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let delta = required_string(map, "delta", "", ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        self.parts.push_reasoning(&item_id, output_index, &delta);
        let mut output = self.ensure_thinking_block(output_index, ctx);
        output.push_str(&self.content_delta("thinking_delta", json!({"thinking": delta})));
        Ok(output)
    }

    fn handle_reasoning_done(
        &mut self,
        map: &Map<String, Value>,
        kind: &str,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        self.report_reasoning_summary(kind, ctx);
        let item_id = required_string(map, "item_id", "", ctx)?;
        let text = get_string(map, "text", "", ctx)?.unwrap_or_default();
        let output_index = get_u64(map, "output_index", "", ctx)?.unwrap_or_default();
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let emit = match self.parts.snapshot_reasoning(&item_id, output_index, &text) {
            super::state::Snapshot::Same => None,
            super::state::Snapshot::Missing => Some(text),
            super::state::Snapshot::Suffix(suffix) => Some(suffix),
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/0"),
                    "reasoning snapshot disagrees with the streamed deltas; the streamed reasoning was kept",
                    None,
                );
                None
            }
        };
        if let Some(text) = emit.filter(|text| !text.is_empty()) {
            let mut output = self.ensure_thinking_block(output_index, ctx);
            output.push_str(&self.content_delta("thinking_delta", json!({"thinking": text})));
            Ok(output)
        } else {
            Ok(String::new())
        }
    }

    fn handle_reasoning_summary_part(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        report_reasoning_part_fields(map, ctx);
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
            self.created = crate::util::get_i64_lossy(response, "created_at", "", ctx)?
                .unwrap_or_else(|| ctx.options.timestamp_now());
            if let Some(created_at) = response.get("created_at").filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    "/response/created_at",
                    "Anthropic Messages have no creation timestamp",
                    Some(created_at),
                );
            }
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
            decode_tool_usage(response, "/response", &mut self.usage, ctx)?;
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
            self.service_tier_emitted = true;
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
        let raw_output_index = output_index;
        report_item_id_drop(item, raw_output_index, ctx);
        let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
        let (output_index, _item_id, mismatch) =
            self.parts.resolve_identity(output_index, &item_id);
        if mismatch {
            ctx.losses.approximated(
                format!("/output/{raw_output_index}"),
                "Responses stream item identity changed between events; events were reconciled by item identity",
                None,
            );
        }
        if !self.parts.note_added_item(output_index) {
            return Ok(String::new());
        }
        let kind = required_string(item, "type", "/item", ctx)?;
        report_item_fields(item, &kind, ctx);
        match kind.as_str() {
            "function_call" | "custom_tool_call" => {
                if self.tools.contains_key(&output_index) {
                    // A complete `output_item.done` already recovered this
                    // call; a late `added` event must not duplicate it.
                    return Ok(String::new());
                }
                if let Some(value) = item.get("async").filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        "/item/async",
                        format!("{} tool calls have no `async` field", ctx.to),
                        Some(value),
                    );
                }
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
                            arguments_done: false,
                            emitted_block: false,
                            custom,
                            caller: None,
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
                let caller = match item.get("caller").filter(|value| !value.is_null()) {
                    Some(value @ Value::Object(object))
                        if object.get("type").and_then(Value::as_str) == Some("direct") =>
                    {
                        Some(value.clone())
                    }
                    Some(value) => {
                        ctx.losses.dropped(
                            "/item/caller",
                            "only direct tool callers are shared by Anthropic Messages",
                            Some(value),
                        );
                        None
                    }
                    None => None,
                };
                let name = fold_tool_namespace(item, &name, "/item", ctx);
                let name = crate::util::sanitize_anthropic_name(&name, 128, "/item/name", ctx);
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
                        arguments_done: false,
                        emitted_block: false,
                        custom,
                        caller,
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
            "message" => Ok(String::new()),
            other => {
                if self.reported_unknown_items.insert(output_index) {
                    ctx.losses.dropped(
                        "/item",
                        format!(
                            "Responses output item type `{other}` has no Anthropic representation"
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
        reconcile: bool,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        self.require_started(ctx)?;
        let output_index = get_u64(map, "output_index", "", ctx)?
            .ok_or_else(|| ctx.invalid("/output_index", "missing `output_index`"))?;
        let item = get_object(map, "item", "", ctx)?
            .ok_or_else(|| ctx.invalid("/item", "missing item object"))?;
        let raw_output_index = output_index;
        report_item_id_drop(item, raw_output_index, ctx);
        let item_id = get_string(item, "id", "/item", ctx)?.unwrap_or_default();
        let (output_index, item_id, mismatch) = self.parts.resolve_identity(output_index, &item_id);
        if mismatch {
            ctx.losses.approximated(
                format!("/output/{raw_output_index}"),
                "Responses stream item identity changed between events; events were reconciled by item identity",
                None,
            );
        }
        if !reconcile && self.parts.done_item_seen(output_index, &item_id) {
            return Ok(String::new());
        }
        if !self.parts.done_item_seen(output_index, &item_id) {
            self.parts.note_done_item(output_index, &item_id);
        }
        let kind = required_string(item, "type", "/item", ctx)?;
        report_item_fields(item, &kind, ctx);
        let mut output = String::new();
        match kind.as_str() {
            "message" => {
                output.push_str(&self.handle_done_message(item, &item_id, output_index, ctx)?);
            }
            "reasoning" => {
                output.push_str(&self.handle_done_reasoning(item, &item_id, output_index, ctx)?);
            }
            "function_call" | "custom_tool_call" => {
                output.push_str(&self.handle_done_tool_call(
                    item,
                    kind.as_str(),
                    output_index,
                    ctx,
                )?);
            }
            other => {
                if self.reported_unknown_items.insert(output_index) {
                    ctx.losses.dropped(
                        "/item",
                        format!(
                            "Responses output item type `{other}` has no Anthropic representation"
                        ),
                        Some(&Value::Object(item.clone())),
                    );
                }
            }
        }
        Ok(output)
    }

    fn handle_done_message(
        &mut self,
        item: &Map<String, Value>,
        item_id: &str,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        if let Some(phase) = get_string(item, "phase", "/item", ctx)? {
            ctx.losses.dropped(
                "/item/phase",
                format!(
                    "Responses message phase `{phase}` has no representation in Anthropic Messages"
                ),
                item.get("phase"),
            );
        }
        if let Some(content) = item.get("content").and_then(Value::as_array) {
            for (part_index, part) in content.iter().enumerate() {
                if let Some(part) = part.as_object() {
                    let part_path = format!("/item/content/{part_index}");
                    report_text_metadata(part, &part_path, ctx);
                    if let Some(kind) = part.get("type").and_then(Value::as_str) {
                        report_part_fields(part, kind, &part_path, ctx);
                    }
                }
            }
        }
        for (content_index, part_kind, text, _) in ordered_message_parts(item) {
            let snapshot = match part_kind {
                MessagePartKind::Text => {
                    self.parts
                        .snapshot_text(item_id, output_index, content_index, &text)
                }
                MessagePartKind::Refusal => {
                    // Snapshots can carry a refusal even when no
                    // `response.refusal.*` event was streamed.
                    self.report_refusal_loss(ctx);
                    self.parts
                        .snapshot_refusal(item_id, output_index, content_index, &text)
                }
            };
            let emit = match snapshot {
                super::state::Snapshot::Same => None,
                super::state::Snapshot::Missing => Some(text),
                super::state::Snapshot::Suffix(suffix) => Some(suffix),
                super::state::Snapshot::Conflict => {
                    ctx.losses.approximated(
                        format!("/output/{output_index}/content/{content_index}"),
                        "snapshot disagrees with the streamed deltas; the streamed content was kept",
                        None,
                    );
                    None
                }
            };
            if let Some(text) = emit.filter(|text| !text.is_empty()) {
                output.push_str(&self.ensure_text_block(output_index, content_index, ctx));
                output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                if let Some(active) = self.active.as_ref()
                    && active.output_index == output_index
                    && active.kind == ActiveKind::Text
                {
                    output.push_str(&self.close_active(ctx));
                }
            }
        }
        if let Some(active) = self.active.as_ref()
            && active.output_index == output_index
            && active.kind == ActiveKind::Text
        {
            output.push_str(&self.close_active(ctx));
        }
        Ok(output)
    }

    fn handle_done_reasoning(
        &mut self,
        item: &Map<String, Value>,
        item_id: &str,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        let encrypted = get_string(item, "encrypted_content", "/item", ctx)?
            .or_else(|| self.reasoning_encrypted.remove(&output_index));
        if let Some(encrypted) = encrypted.as_ref().filter(|value| !value.is_empty()) {
            ctx.losses.approximated(
                "/item/encrypted_content",
                "provider-scoped OpenAI encrypted_content is copied as an Anthropic thinking signature; the target provider may reject it",
                Some(&Value::String(encrypted.clone())),
            );
        }
        report_reasoning_snapshot_metadata(item, output_index, ctx);
        let text = reasoning_text(item);
        if text.is_empty() && encrypted.is_some() {
            ctx.losses.approximated(
                format!("/output/{output_index}"),
                "an encrypted-only reasoning item was emitted as an Anthropic thinking block; the original thinking/redacted_thinking distinction cannot be recovered",
                None,
            );
        }
        let emit = match self.parts.snapshot_reasoning(item_id, output_index, &text) {
            super::state::Snapshot::Same => None,
            super::state::Snapshot::Missing => Some(text),
            super::state::Snapshot::Suffix(suffix) => Some(suffix),
            super::state::Snapshot::Conflict => {
                ctx.losses.approximated(
                    format!("/output/{output_index}/content/0"),
                    "reasoning snapshot disagrees with the streamed deltas; the streamed reasoning was kept",
                    None,
                );
                None
            }
        };
        if let Some(text) = emit.filter(|text| !text.is_empty()) {
            output.push_str(&self.ensure_thinking_block(output_index, ctx));
            output.push_str(&self.content_delta("thinking_delta", json!({"thinking": text})));
        }
        if let Some(active) = self.active.as_mut()
            && active.output_index == output_index
            && active.kind == ActiveKind::Thinking
        {
            active.signature = encrypted.clone();
            output.push_str(&self.close_active(ctx));
            self.thinking_done.insert(output_index);
        } else if let Some(encrypted) = encrypted
            && !self.thinking_done.contains(&output_index)
        {
            output.push_str(&self.ensure_thinking_block(output_index, ctx));
            if let Some(active) = self.active.as_mut() {
                active.signature = Some(encrypted);
            }
            output.push_str(&self.close_active(ctx));
            self.thinking_done.insert(output_index);
        }
        Ok(output)
    }

    fn handle_done_tool_call(
        &mut self,
        item: &Map<String, Value>,
        kind: &str,
        output_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let mut output = String::new();
        if let Some(value) = item.get("async").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                "/item/async",
                "Anthropic Messages tool calls have no `async` field",
                Some(value),
            );
        }
        if !self.tools.contains_key(&output_index) {
            // Recover a tool call that was only delivered as a complete
            // `output_item.done` item.
            let call_id = get_string(item, "call_id", "/item", ctx)?.unwrap_or_default();
            let name = get_string(item, "name", "/item", ctx)?.unwrap_or_default();
            let custom = kind == "custom_tool_call";
            if call_id.is_empty() || name.is_empty() {
                ctx.losses.dropped(
                    format!("/output/{output_index}"),
                    "streamed tool call did not carry both a call id and a name; it was dropped",
                    Some(&Value::Object(item.clone())),
                );
            } else {
                let caller = match item.get("caller").filter(|value| !value.is_null()) {
                    Some(value @ Value::Object(object))
                        if object.get("type").and_then(Value::as_str) == Some("direct") =>
                    {
                        Some(value.clone())
                    }
                    Some(value) => {
                        ctx.losses.dropped(
                            "/item/caller",
                            "only direct tool callers are shared by Anthropic Messages",
                            Some(value),
                        );
                        None
                    }
                    None => None,
                };
                let name =
                    fold_tool_namespace(item, &name, &format!("/output/{output_index}"), ctx);
                let name = crate::util::sanitize_anthropic_name(&name, 128, "/item/name", ctx);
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
                let arguments = if custom {
                    get_string(item, "input", "/item", ctx)?.unwrap_or_default()
                } else {
                    get_string(item, "arguments", "/item", ctx)?.unwrap_or_default()
                };
                self.has_tools = true;
                self.tools.insert(
                    output_index,
                    AnthropicTool {
                        id,
                        name,
                        arguments,
                        prefilled: false,
                        emitted_arguments: false,
                        arguments_done: true,
                        emitted_block: false,
                        custom,
                        caller,
                        dropped: false,
                    },
                );
            }
        }
        if let Some(tool) = self.tools.get(&output_index).filter(|tool| !tool.dropped) {
            if let Some(value) = item.get("namespace").filter(|value| !value.is_null()) {
                ctx.losses.approximated(
                    format!("/output/{output_index}/namespace"),
                    "tool call namespace arrived after the streamed name was emitted; it was ignored",
                    Some(value),
                );
            }
            if let Some(name) = get_string(item, "name", "/item", ctx)?
                && name != tool.name
            {
                ctx.losses.approximated(
                    "/item/name",
                    "tool call name changed after the Anthropic tool_use block was emitted; the first name was kept",
                    Some(&Value::String(name)),
                );
            }
        }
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
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments_done = true;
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
        let (output_index, item_id) =
            resolve_stream_identity(&mut self.parts, output_index, item_id, ctx);
        let content_index = get_u64(map, "content_index", "", ctx)?.unwrap_or(0);
        let part = get_object(map, "part", "", ctx)?
            .ok_or_else(|| ctx.invalid("/part", "missing content part"))?;
        let kind = required_string(part, "type", "/part", ctx)?;
        report_part_fields(part, &kind, "/part", ctx);
        let mut output = String::new();
        match kind.as_str() {
            "output_text" => {
                report_text_metadata(part, "/part", ctx);
                let text = get_string(part, "text", "/part", ctx)?.unwrap_or_default();
                let emit = match self.parts.snapshot_text(
                    &item_id,
                    output_index,
                    content_index,
                    &text,
                ) {
                    super::state::Snapshot::Same => None,
                    super::state::Snapshot::Missing => Some(text),
                    super::state::Snapshot::Suffix(suffix) => Some(suffix),
                    super::state::Snapshot::Conflict => {
                        ctx.losses.approximated(
                            format!("/output/{output_index}/content/{content_index}"),
                            "text snapshot disagrees with the streamed deltas; the streamed text was kept",
                            None,
                        );
                        None
                    }
                };
                if let Some(text) = emit.filter(|text| !text.is_empty()) {
                    output.push_str(&self.ensure_text_block(output_index, content_index, ctx));
                    output.push_str(&self.content_delta("text_delta", json!({"text": text})));
                }
                if done
                    && let Some(active) = self.active.as_ref()
                    && active.output_index == output_index
                    && active.kind == ActiveKind::Text
                {
                    output.push_str(&self.close_active(ctx));
                }
            }
            "refusal" => {
                let refusal = get_string(part, "refusal", "/part", ctx)?.unwrap_or_default();
                // A `content_part.added/done` snapshot is another way to
                // deliver refusal content; it must report the same loss as the
                // `response.refusal.*` delta path.
                self.report_refusal_loss(ctx);
                let emit = match self.parts.snapshot_refusal(
                    &item_id,
                    output_index,
                    content_index,
                    &refusal,
                ) {
                    super::state::Snapshot::Same => None,
                    super::state::Snapshot::Missing => Some(refusal),
                    super::state::Snapshot::Suffix(suffix) => Some(suffix),
                    super::state::Snapshot::Conflict => {
                        ctx.losses.approximated(
                            format!("/output/{output_index}/content/{content_index}"),
                            "refusal snapshot disagrees with the streamed deltas; the streamed refusal was kept",
                            None,
                        );
                        None
                    }
                };
                if let Some(refusal) = emit.filter(|refusal| !refusal.is_empty()) {
                    output.push_str(&self.ensure_text_block(output_index, content_index, ctx));
                    output.push_str(&self.content_delta("text_delta", json!({"text": refusal})));
                }
                if done
                    && let Some(active) = self.active.as_ref()
                    && active.output_index == output_index
                    && active.kind == ActiveKind::Text
                {
                    output.push_str(&self.close_active(ctx));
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
        if tool.arguments_done {
            ctx.losses.dropped(
                format!("/output/{output_index}/arguments"),
                "tool argument delta arrived after the argument stream was closed; it was ignored",
                Some(&Value::String(delta.to_owned())),
            );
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
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.arguments_done = true;
            if !tool.dropped && !tool.emitted_arguments && !arguments.is_empty() {
                tool.arguments = arguments.to_owned();
            }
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
        let caller = tool.caller.clone();
        if let Some(tool) = self.tools.get_mut(&output_index) {
            tool.emitted_block = true;
            tool.emitted_arguments = true;
        }
        if !self.emitted_tool_ids.insert(id.clone()) {
            ctx.losses.dropped(
                format!("/output/{output_index}/call_id"),
                format!(
                    "duplicate tool_use id `{id}`; Anthropic streams require unique tool_use ids, so this call was dropped"
                ),
                Some(&Value::String(id)),
            );
            return String::new();
        }
        let mut output = self.close_active(ctx);
        let index = self.next_block;
        self.next_block += 1;
        let mut content_block = json!({
            "type": "tool_use",
            "id": id,
            "name": name,
            "input": {}
        });
        if let Some(caller) = caller
            && let Some(map) = content_block.as_object_mut()
        {
            map.insert("caller".into(), caller);
        }
        output.push_str(&event_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": content_block
            })
            .to_string(),
        ));
        let full_arguments = if custom {
            serde_json::to_string(&json!({"input": arguments})).unwrap_or_else(|_| "{}".into())
        } else if arguments.is_empty() {
            ctx.losses.synthesized(
                format!("/output/{output_index}/arguments"),
                "empty tool arguments were replaced with an empty object",
                None,
            );
            "{}".to_owned()
        } else {
            let path = format!("/output/{output_index}/arguments");
            let _ = crate::util::parse_tool_arguments(&arguments, &path, ctx);
            if crate::util::valid_tool_arguments(&arguments) {
                arguments
            } else {
                "{}".to_owned()
            }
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

    /// Anthropic has no refusal content block; every delivery path (delta,
    /// content-part snapshot or item snapshot) must report the approximation
    /// exactly once.
    fn report_refusal_loss(&mut self, ctx: &mut Ctx<'_>) {
        if !self.reported_refusal {
            self.reported_refusal = true;
            ctx.losses.approximated(
                "/output",
                "Responses refusal content is streamed as Anthropic text",
                None,
            );
        }
    }

    fn ensure_text_block(
        &mut self,
        output_index: u64,
        content_index: u64,
        ctx: &mut Ctx<'_>,
    ) -> String {
        if let Some(active) = self.active.as_ref()
            && active.output_index == output_index
            && active.kind == ActiveKind::Text
            && active.content_index == content_index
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
            content_index,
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
            content_index: 0,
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

    /// Replay terminal snapshot content that incremental events did not carry.
    fn replay_terminal_output(
        &mut self,
        response: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        let Some(output) = response.get("output").and_then(Value::as_array) else {
            return Ok(String::new());
        };
        let mut rendered = String::new();
        for (index, item) in output.iter().enumerate() {
            let raw_output_index = index as u64;
            let raw_item_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            let (output_index, item_id, mismatch) =
                self.parts.resolve_identity(raw_output_index, raw_item_id);
            if mismatch {
                ctx.losses.approximated(
                    format!("/output/{raw_output_index}"),
                    "Responses stream item identity changed between events; events were reconciled by item identity",
                    None,
                );
            }
            if matches!(
                item.get("type").and_then(Value::as_str),
                Some("function_call" | "custom_tool_call")
            ) {
                self.has_tools = true;
            }
            if !self.parts.added_item_seen(output_index)
                && !self.parts.done_item_seen(output_index, &item_id)
            {
                if let Some(max) = self.parts.max_output_index()
                    && output_index < max
                {
                    ctx.losses.reordered(
                        format!("/output/{output_index}"),
                        "terminal snapshot item was replayed after higher-index streamed items; the source output order was changed",
                    );
                }
                let event = json!({"output_index": output_index, "item": item});
                let event = as_object(&event, "", ctx)?;
                rendered.push_str(&self.handle_item_added(event, ctx)?);
            }
            let reconcile = self.parts.done_item_seen(output_index, &item_id);
            let event = json!({"output_index": output_index, "item": item});
            let event = as_object(&event, "", ctx)?;
            rendered.push_str(&self.handle_item_done(event, reconcile, ctx)?);
        }
        Ok(rendered)
    }

    fn handle_response_end(
        &mut self,
        map: &Map<String, Value>,
        ctx: &mut Ctx<'_>,
    ) -> Result<String, Error> {
        if self.stopped {
            return Ok(String::new());
        }
        if let Some(error) = failed_error(map) {
            if let Some(response) = map.get("response").and_then(Value::as_object) {
                report_stream_response_fields(response, ctx);
                crate::convert::openai_responses::response::report_failed_response_fields(
                    response,
                    "/response",
                    ctx,
                );
            }
            let start = ctx.losses.as_slice().len();
            let value = json!({"error": Value::Object(error.clone())});
            let mut error = super::super::error::decode(&value, ctx)?;
            error.rebase_source_paths("/response");
            rebase_error_losses(ctx, start, "/response");
            let rendered = crate::convert::anthropic_messages::error::encode(&error, ctx)?;
            self.stopped = true;
            return Ok(event_frame("error", &rendered.to_string()));
        }
        let response = get_object(map, "response", "", ctx)?
            .ok_or_else(|| ctx.invalid("/response", "missing response object"))?;
        let mut output = String::new();
        if !self.started {
            ctx.losses.synthesized(
                "/response",
                "Responses stream began at the terminal response; earlier events were absent",
                None,
            );
            let mut start = Map::new();
            start.insert("response".into(), Value::Object(response.clone()));
            output.push_str(&self.handle_response_start(&start, ctx)?);
        }
        report_stream_response_fields(response, ctx);
        output.push_str(&self.replay_terminal_output(response, ctx)?);
        let status = get_string(response, "status", "/response", ctx)?;
        let incomplete_reason = match get_object(response, "incomplete_details", "/response", ctx)?
        {
            Some(details) => get_string(details, "reason", "/response/incomplete_details", ctx)?,
            None => None,
        };
        if let Some(usage) = get_object(response, "usage", "/response", ctx)? {
            self.usage = decode_usage(usage, "/response/usage", ctx)?;
        }
        decode_tool_usage(response, "/response", &mut self.usage, ctx)?;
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
        output.push_str(&self.finish_stream(ctx));
        Ok(output)
    }

    fn finish_stream(&mut self, ctx: &mut Ctx<'_>) -> String {
        let mut output = String::new();
        if self.stop.is_none() {
            ctx.losses.synthesized(
                "/status",
                "Responses stream ended without a final response; the stream was terminated",
                None,
            );
            for (output_index, tool) in &self.tools {
                if tool.dropped || tool.emitted_block {
                    continue;
                }
                ctx.losses.dropped(
                    format!("/output/{output_index}"),
                    "Responses stream ended before the tool call was complete; the tool call was dropped",
                    Some(&json!({
                        "id": tool.id,
                        "name": tool.name,
                        "arguments": tool.arguments
                    })),
                );
            }
            self.stopped = true;
            return event_frame(
                "error",
                &json!({
                    "type": "error",
                    "error": {
                        "type": "api_error",
                        "message": "upstream stream ended before a final response"
                    }
                })
                .to_string(),
            );
        }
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
        let stop = self.stop.clone().expect("checked above");
        let usage = anthropic_delta_usage(&self.usage, ctx);
        // Anthropic's delta usage has no `service_tier`; the field belongs to
        // `message_start.message.usage`, which has already been emitted.
        if let Some(tier) = self.service_tier
            && !self.service_tier_emitted
        {
            let tier = service_tier_to_anthropic_response(tier, "/response/service_tier", ctx);
            ctx.losses.dropped(
                "/response/service_tier",
                format!(
                    "Anthropic stream usage only carries `service_tier` at message start; `{tier}` was dropped"
                ),
                None,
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
        if let Some(obfuscation) = value.get("obfuscation").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                "/obfuscation",
                "Anthropic streams have no obfuscation padding field",
                Some(obfuscation),
            );
        }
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
