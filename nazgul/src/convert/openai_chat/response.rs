use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{read_reasoning, stop_to_openai},
    ir::{Block, Response, ServiceTier, StopReason, TextBlock, ThinkingBlock, Usage},
    util::{
        Ctx, as_array, as_object, get_array, get_i64, get_object, get_string, get_u64, join_key,
        join_path, required_string, type_name,
    },
};

use super::content::{decode_legacy_function_call, decode_tool_calls, encode_assistant_blocks};

const RESPONSE_KEYS: &[&str] = &[
    "id",
    "object",
    "created",
    "model",
    "choices",
    "usage",
    "service_tier",
    "system_fingerprint",
    "metadata",
    "moderation",
];
const CHOICE_KEYS: &[&str] = &["index", "message", "finish_reason", "logprobs"];
const MESSAGE_KEYS: &[&str] = &[
    "role",
    "content",
    "refusal",
    "tool_calls",
    "function_call",
    "annotations",
    "audio",
    "reasoning_content",
    "reasoning",
];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Response, Error> {
    let map = as_object(value, "", ctx)?;
    let id = required_string(map, "id", "", ctx)?;
    let model = required_string(map, "model", "", ctx)?;
    let created_at = get_i64(map, "created", "", ctx)?;
    let service_tier = get_string(map, "service_tier", "", ctx)?
        .and_then(|tier| parse_service_tier(&tier, "/service_tier", ctx));
    let system_fingerprint = get_string(map, "system_fingerprint", "", ctx)?;

    let choices = get_array(map, "choices", "", ctx)?
        .ok_or_else(|| ctx.invalid("/choices", "missing required field"))?;
    if choices.is_empty() {
        return Err(ctx.invalid("/choices", "at least one choice is required"));
    }
    let mut selected = None;
    let mut first = None;
    for (index, choice) in choices.iter().enumerate() {
        let choice_map = as_object(choice, &format!("/choices/{index}"), ctx)?;
        let choice_index = get_u64(choice_map, "index", &format!("/choices/{index}"), ctx)?
            .unwrap_or(index as u64);
        if choice_index == 0 && selected.is_none() {
            selected = Some((index, choice));
        }
        if first.is_none() {
            first = Some((index, choice, choice_index));
        }
    }
    let (selected_index, selected_choice) = if let Some(selected) = selected {
        selected
    } else {
        let Some((index, choice, choice_index)) = first else {
            return Err(ctx.invalid("/choices", "at least one choice is required"));
        };
        ctx.losses.dropped(
            "/choices",
            format!("no choice with index 0; used choice with index {choice_index}"),
            None,
        );
        (index, choice)
    };
    for (index, choice) in choices.iter().enumerate() {
        if index != selected_index {
            let choice_index = choice
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(index as u64);
            ctx.losses.dropped(
                format!("/choices/{index}"),
                format!(
                    "{} supports one response; dropped choice with index {choice_index}",
                    ctx.to
                ),
                None,
            );
        }
    }

    let choice_path = format!("/choices/{selected_index}");
    let choice = as_object(selected_choice, &choice_path, ctx)?;
    let logprobs_path = join_path(&choice_path, "logprobs");
    let logprobs = choice.get("logprobs").filter(|value| !value.is_null());
    if let Some(value) = logprobs
        && !value.is_object()
    {
        ctx.losses.invalid(
            &logprobs_path,
            "logprobs must be an object; it was dropped",
            Some(value),
        );
    }
    let mut content_logprobs = match logprobs
        .and_then(|value| value.as_object())
        .and_then(|value| value.get("content"))
        .filter(|value| !value.is_null())
    {
        Some(value) => as_array(value, &join_path(&logprobs_path, "content"), ctx)?.clone(),
        None => Vec::new(),
    };
    if ctx.to == crate::Format::AnthropicMessages && !content_logprobs.is_empty() {
        ctx.losses.dropped(
            &logprobs_path,
            "Anthropic Messages has no logprobs",
            logprobs.and_then(|value| value.get("content")),
        );
        content_logprobs.clear();
    }
    if let Some(value) = logprobs.and_then(|value| value.as_object()) {
        for field in ["refusal", "audio"] {
            if value
                .get(field)
                .is_some_and(|value| value.as_array().is_some_and(|items| !items.is_empty()))
            {
                ctx.losses.dropped(
                    join_path(&logprobs_path, field),
                    "this logprobs channel has no representation in the target protocol",
                    value.get(field),
                );
            }
        }
        ctx.unknown_fields(value, &["content", "refusal", "audio"], &logprobs_path);
    }
    let message = get_object(choice, "message", &choice_path, ctx)?
        .ok_or_else(|| ctx.invalid(&choice_path, "choice is missing `message`"))?;
    let content = decode_message(
        message,
        &join_path(&choice_path, "message"),
        &content_logprobs,
        &logprobs_path,
        ctx,
    )?;
    let stop = decode_finish_reason(
        choice.get("finish_reason"),
        &join_path(&choice_path, "finish_reason"),
        ctx,
    )?;
    ctx.unknown_fields(choice, CHOICE_KEYS, &choice_path);

    let usage = match get_object(map, "usage", "", ctx)? {
        Some(usage) => decode_usage(usage, "/usage", ctx)?,
        None => Usage::default(),
    };

    let mut metadata = BTreeMap::new();
    if let Some(value) = get_object(map, "metadata", "", ctx)? {
        for (key, value) in value {
            if let Some(value) = value.as_str() {
                metadata.insert(key.clone(), value.to_owned());
            } else if !value.is_null() {
                ctx.losses.invalid(
                    join_key("/metadata", key),
                    "OpenAI metadata values must be strings",
                    Some(value),
                );
            }
        }
    }
    ctx.unknown_fields(map, RESPONSE_KEYS, "");

    Ok(Response {
        id,
        model,
        created_at,
        content,
        stop,
        stop_sequence: None,
        usage,
        usage_synthesized: false,
        service_tier,
        system_fingerprint,
        audio: message
            .get("audio")
            .filter(|value| !value.is_null())
            .cloned(),
        source_message_path: join_path(&choice_path, "message"),
        source_stop_path: join_path(&choice_path, "finish_reason"),
        source_usage_path: "/usage".into(),
        metadata,
        reasoning: None,
        moderation: map
            .get("moderation")
            .filter(|value| !value.is_null())
            .cloned(),
        cache_diagnostics: None,
    })
}

fn decode_message(
    message: &Map<String, Value>,
    path: &str,
    logprobs: &[Value],
    logprobs_path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    let mut blocks = Vec::new();
    if let Some(role) = get_string(message, "role", path, ctx)?
        && role != "assistant"
    {
        ctx.losses.approximated(
            join_path(path, "role"),
            format!("unexpected response role `{role}`; emitted as assistant content"),
            None,
        );
    }
    match message.get("content") {
        None | Some(Value::Null) => {
            if !logprobs.is_empty() {
                ctx.losses.dropped(
                    logprobs_path,
                    "token logprobs without message content cannot be represented",
                    None,
                );
            }
        }
        Some(Value::String(text)) => {
            if !text.is_empty() {
                let content_logprobs_path = join_path(logprobs_path, "content");
                let logprobs = crate::convert::logprobs::align_to_text(
                    text,
                    logprobs,
                    &content_logprobs_path,
                    ctx,
                );
                blocks.push(Block::Text(TextBlock {
                    text: text.clone(),
                    logprobs,
                    logprobs_path: content_logprobs_path,
                    source_path: join_path(path, "content"),
                    ..Default::default()
                }));
            } else if !logprobs.is_empty() {
                ctx.losses.dropped(
                    logprobs_path,
                    "token logprobs without message content cannot be represented",
                    None,
                );
            }
        }
        Some(other) => {
            return Err(ctx.invalid(
                &join_path(path, "content"),
                format!("expected string or null, found {}", type_name(other)),
            ));
        }
    }
    if let Some(refusal) = get_string(message, "refusal", path, ctx)? {
        blocks.push(Block::Refusal(crate::ir::RefusalBlock {
            text: refusal,
            source_path: join_path(path, "refusal"),
        }));
    }
    if let Some(calls) = message.get("tool_calls").filter(|value| !value.is_null()) {
        blocks.extend(decode_tool_calls(
            calls,
            &join_path(path, "tool_calls"),
            ctx,
        )?);
    }
    if let Some(call) = message
        .get("function_call")
        .filter(|value| !value.is_null())
    {
        blocks.push(decode_legacy_function_call(
            call,
            &join_path(path, "function_call"),
            crate::util::synthetic_tool_id(
                "call_legacy_response",
                &join_path(path, "function_call"),
            ),
            ctx,
        )?);
    }
    let annotations = crate::convert::annotations::decode_chat(
        message.get("annotations"),
        &join_path(path, "annotations"),
        ctx,
    );
    if !annotations.is_empty() {
        if let Some(Block::Text(text)) = blocks
            .iter_mut()
            .find(|block| matches!(block, Block::Text(_)))
        {
            text.annotations.extend(annotations);
            text.annotations_path = join_path(path, "annotations");
        } else {
            ctx.losses.dropped(
                join_path(path, "annotations"),
                "annotations require a text content block in the target protocol",
                message.get("annotations"),
            );
        }
    }
    let options = ctx.options;
    if let Some((reasoning, field)) = read_reasoning(message, options, path, ctx)
        && !reasoning.is_empty()
    {
        blocks.insert(
            0,
            Block::Thinking(ThinkingBlock {
                text: reasoning,
                signature: None,
                source_path: join_path(path, &field),
            }),
        );
    }
    ctx.unknown_fields_with_thinking(message, MESSAGE_KEYS, path);
    Ok(blocks)
}

pub(crate) fn decode_finish_reason(
    value: Option<&Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<StopReason>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(reason)) => Ok(Some(match reason.as_str() {
            "stop" => StopReason::EndTurn,
            "length" => StopReason::MaxTokens,
            "tool_calls" => StopReason::ToolUse,
            "function_call" => {
                ctx.losses.approximated(
                    path,
                    "legacy OpenAI `function_call` finish reason mapped to `tool_use`",
                    None,
                );
                StopReason::ToolUse
            }
            "content_filter" => StopReason::ContentFilter,
            "insufficient_system_resource" => StopReason::InterruptedSystemResource,
            "aborted" => StopReason::Aborted,
            other => {
                ctx.losses.dropped(
                    path,
                    format!("unknown OpenAI finish reason `{other}`"),
                    value,
                );
                StopReason::Unknown(other.to_owned())
            }
        })),
        Some(other) => Err(ctx.invalid(
            path,
            format!("expected string or null, found {}", type_name(other)),
        )),
    }
}

pub(crate) fn decode_usage(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Usage, Error> {
    let prompt_tokens = get_u64(map, "prompt_tokens", path, ctx)?;
    let completion_tokens = get_u64(map, "completion_tokens", path, ctx)?;
    let total_tokens = get_u64(map, "total_tokens", path, ctx)?;
    let deepseek_hit = get_u64(map, "prompt_cache_hit_tokens", path, ctx)?;
    let deepseek_miss = get_u64(map, "prompt_cache_miss_tokens", path, ctx)?;

    let mut usage = Usage {
        output_tokens: completion_tokens,
        total_tokens,
        ..Usage::default()
    };

    if let Some(details) = get_object(map, "prompt_tokens_details", path, ctx)? {
        let details_path = join_path(path, "prompt_tokens_details");
        let cached = get_u64(details, "cached_tokens", &details_path, ctx)?;
        let cache_write = get_u64(details, "cache_write_tokens", &details_path, ctx)?;
        let audio = get_u64(details, "audio_tokens", &details_path, ctx)?;
        usage.cache_read_tokens = cached.or(deepseek_hit);
        usage.cache_write_tokens = cache_write;
        usage.audio_input_tokens = audio;
        for field in ["text_tokens", "image_tokens"] {
            if let Some(value) = details.get(field).filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    join_path(&details_path, field),
                    format!("{} usage has no text/image input token breakdown", ctx.to),
                    Some(value),
                );
            }
        }
        ctx.unknown_fields(
            details,
            &[
                "cached_tokens",
                "cache_write_tokens",
                "audio_tokens",
                "text_tokens",
                "image_tokens",
            ],
            &details_path,
        );
    } else {
        usage.cache_read_tokens = deepseek_hit;
    }

    if let Some(details) = get_object(map, "completion_tokens_details", path, ctx)? {
        let details_path = join_path(path, "completion_tokens_details");
        usage.reasoning_tokens = get_u64(details, "reasoning_tokens", &details_path, ctx)?;
        usage.audio_output_tokens = get_u64(details, "audio_tokens", &details_path, ctx)?;
        usage.accepted_prediction_tokens =
            get_u64(details, "accepted_prediction_tokens", &details_path, ctx)?;
        usage.rejected_prediction_tokens =
            get_u64(details, "rejected_prediction_tokens", &details_path, ctx)?;
        if let Some(value) = details.get("text_tokens").filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(&details_path, "text_tokens"),
                format!("{} usage has no text output token breakdown", ctx.to),
                Some(value),
            );
        }
        ctx.unknown_fields(
            details,
            &[
                "reasoning_tokens",
                "audio_tokens",
                "accepted_prediction_tokens",
                "rejected_prediction_tokens",
                "text_tokens",
            ],
            &details_path,
        );
    }

    let cache_read = usage.cache_read_tokens.unwrap_or(0);
    let cache_write = usage.cache_write_tokens.unwrap_or(0);
    let cache_total = cache_read.saturating_add(cache_write);
    usage.input_tokens = if let Some(miss) = deepseek_miss {
        Some(miss)
    } else {
        prompt_tokens.map(|prompt| prompt.saturating_sub(cache_total))
    };
    if let Some(prompt) = prompt_tokens
        && prompt < cache_total
    {
        ctx.losses.invalid(
            path,
            "prompt_tokens is smaller than the cached/cache-write token counts",
            None,
        );
    }
    if deepseek_hit.is_some() && usage.cache_read_tokens != deepseek_hit {
        ctx.losses.dropped(
            path,
            "`prompt_cache_hit_tokens` disagreed with `prompt_tokens_details.cached_tokens`",
            None,
        );
    }
    ctx.unknown_fields(
        map,
        &[
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
            "prompt_tokens_details",
            "completion_tokens_details",
            "prompt_cache_hit_tokens",
            "prompt_cache_miss_tokens",
        ],
        path,
    );
    Ok(usage)
}

pub(crate) fn parse_service_tier(
    value: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<ServiceTier> {
    match value {
        "auto" => Some(ServiceTier::Auto),
        "default" => Some(ServiceTier::Default),
        "flex" => Some(ServiceTier::Flex),
        "scale" => Some(ServiceTier::Scale),
        "priority" => Some(ServiceTier::Priority),
        "fast" => Some(ServiceTier::Fast),
        "ultrafast" => Some(ServiceTier::Ultrafast),
        other => {
            ctx.losses
                .dropped(path, format!("unknown OpenAI service tier `{other}`"), None);
            None
        }
    }
}

pub(crate) fn encode(response: &Response, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let created = match response.created_at {
        Some(created) => created,
        None => {
            ctx.losses.synthesized(
                "/created",
                "Anthropic responses have no creation timestamp; a value was synthesized",
                None,
            );
            ctx.options.timestamp_now()
        }
    };
    let message = encode_message(response, ctx);
    let has_tool_use = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    let finish_reason = match &response.stop {
        Some(stop) => {
            let stop = crate::convert::reconcile_stop_with_tools(
                stop,
                has_tool_use,
                &response.source_stop_path,
                ctx,
            );
            Value::String(stop_to_openai(&stop, &response.source_stop_path, ctx).into())
        }
        None => {
            let (stop, description) = if has_tool_use {
                (
                    StopReason::ToolUse,
                    "Anthropic response has no stop reason; `tool_calls` was synthesized from the tool content",
                )
            } else {
                (
                    StopReason::EndTurn,
                    "Anthropic response has no stop reason; `stop` was synthesized",
                )
            };
            ctx.losses
                .synthesized(&response.source_stop_path, description, None);
            Value::String(stop_to_openai(&stop, &response.source_stop_path, ctx).into())
        }
    };
    if response.stop_sequence.is_some() {
        ctx.losses.dropped(
            "/stop_sequence",
            "OpenAI Chat Completions has no matched stop-sequence field",
            None,
        );
    }
    if let Some(diagnostics) = &response.cache_diagnostics {
        ctx.losses.dropped(
            &diagnostics.source_path,
            "OpenAI Chat Completions responses have no prompt cache diagnostics",
            None,
        );
    }

    let mut logprobs = Vec::new();
    for block in &response.content {
        if let Block::Text(text) = block {
            logprobs.extend(text.logprobs.iter().cloned());
        }
    }
    let logprobs = crate::convert::logprobs::to_chat(&logprobs, "/logprobs", ctx);
    let mut choice = Map::new();
    choice.insert("index".into(), Value::Number(0.into()));
    choice.insert("message".into(), message);
    choice.insert(
        "logprobs".into(),
        if logprobs.is_empty() {
            Value::Null
        } else {
            json!({"content": logprobs, "refusal": Value::Null})
        },
    );
    choice.insert("finish_reason".into(), finish_reason);

    let mut map = Map::new();
    map.insert("id".into(), Value::String(response.id.clone()));
    map.insert("object".into(), Value::String("chat.completion".into()));
    map.insert("created".into(), Value::Number(created.into()));
    map.insert("model".into(), Value::String(response.model.clone()));
    map.insert("choices".into(), Value::Array(vec![Value::Object(choice)]));
    if !response.usage.is_empty() || response.usage_synthesized {
        map.insert(
            "usage".into(),
            encode_usage(&response.usage, &response.source_usage_path, ctx),
        );
    }
    let tier_path = crate::util::source_path(
        ctx.from,
        "usage/service_tier",
        "service_tier",
        "service_tier",
    );
    if let Some(tier) = crate::convert::openai_response_service_tier(
        response.service_tier.or(response.usage.service_tier),
        response.usage.speed,
        crate::Format::OpenAiChatCompletions,
        &tier_path,
        ctx,
    ) {
        map.insert("service_tier".into(), Value::String(tier));
    }
    if let Some(fingerprint) = &response.system_fingerprint {
        map.insert(
            "system_fingerprint".into(),
            Value::String(fingerprint.clone()),
        );
    }
    if !response.metadata.is_empty() {
        let mut metadata = Map::new();
        for (key, value) in &response.metadata {
            metadata.insert(key.clone(), Value::String(value.clone()));
        }
        map.insert("metadata".into(), Value::Object(metadata));
    }
    if let Some(moderation) = &response.moderation {
        map.insert(
            "moderation".into(),
            crate::convert::moderation::to_chat(moderation, "/moderation", ctx),
        );
    }
    if let Some(reasoning) = &response.reasoning {
        ctx.losses.dropped(
            "/reasoning",
            "Responses response reasoning configuration has no Chat Completions representation",
            Some(reasoning),
        );
    }
    Ok(Value::Object(map))
}

fn encode_message(response: &Response, ctx: &mut Ctx<'_>) -> Value {
    let content_path =
        if response.source_message_path.is_empty() && ctx.from == crate::Format::OpenAiResponses {
            // A Responses output with no message item still has a resolvable
            // `output` array; `/content` would not exist in the source.
            "/output".to_owned()
        } else {
            join_path(&response.source_message_path, "content")
        };
    let payload = encode_assistant_blocks(&response.content, &content_path, ctx);
    if payload.text_blocks.len() > 1 {
        ctx.losses.approximated(
            &content_path,
            "multiple text blocks were concatenated into one OpenAI string; block boundaries were dropped",
            None,
        );
    }

    let mut message = Map::new();
    message.insert("role".into(), Value::String("assistant".into()));
    let content = if payload.text_blocks.is_empty() {
        Value::Null
    } else {
        let mut text = String::new();
        for block in &payload.text_blocks {
            text.push_str(&block.text);
        }
        Value::String(text)
    };
    message.insert("content".into(), content);
    if let Some(refusal) = payload.refusal {
        message.insert("refusal".into(), Value::String(refusal));
    }
    if let Some(reasoning) = payload.reasoning
        && let Some(field) = crate::convert::thinking_field(ctx.options)
    {
        let reasoning_path = response
            .content
            .iter()
            .find_map(|block| match block {
                Block::Thinking(thinking) => Some(thinking.source_path.as_str()),
                _ => None,
            })
            .unwrap_or(&content_path);
        ctx.losses.approximated(
            reasoning_path,
            format!("thinking content was preserved in the non-standard OpenAI `{field}` field"),
            None,
        );
        message.insert(field.into(), Value::String(reasoning));
    }
    if !payload.tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(payload.tool_calls));
    }
    let mut annotations = Vec::new();
    let mut offset = 0u64;
    for text in &payload.text_blocks {
        for annotation in &text.annotations {
            let mut annotation = annotation.clone();
            if annotation.get("type").and_then(Value::as_str) == Some("url_citation")
                && let Some(map) = annotation.as_object_mut()
            {
                for field in ["start_index", "end_index"] {
                    if let Some(index) = map.get(field).and_then(Value::as_u64) {
                        map.insert(
                            field.into(),
                            Value::Number((index.saturating_add(offset)).into()),
                        );
                    }
                }
            }
            annotations.push(annotation);
        }
        offset = offset.saturating_add(text.text.chars().count() as u64);
    }
    if let Some(annotations) =
        crate::convert::annotations::encode_chat(&annotations, &content_path, ctx)
    {
        message.insert("annotations".into(), annotations);
    }
    if let Some(audio) = &response.audio {
        message.insert("audio".into(), audio.clone());
    }
    Value::Object(message)
}

pub(crate) fn encode_usage(usage: &Usage, path: &str, ctx: &mut Ctx<'_>) -> Value {
    if usage.cache_write_5m_tokens.is_some()
        || usage.cache_write_1h_tokens.is_some()
        || usage.cache_write_30m_tokens.is_some()
        || usage.cache_write_12h_tokens.is_some()
    {
        let cache_path = match ctx.from {
            crate::Format::OpenAiResponses => {
                join_path(path, "input_tokens_details/cache_write_tokens_details")
            }
            _ => join_path(path, "cache_creation"),
        };
        ctx.losses
            .dropped(cache_path, "OpenAI has no cache-write TTL breakdown", None);
    }
    if usage.web_search_requests.is_some() || usage.web_fetch_requests.is_some() {
        let tool_path = match ctx.from {
            crate::Format::OpenAiResponses => "/tool_usage/web_search/num_requests".to_owned(),
            _ => join_path(path, "server_tool_use"),
        };
        ctx.losses.dropped(
            tool_path,
            "OpenAI Chat Completions usage has no server-tool counters",
            None,
        );
    }
    let input_tokens = match usage.input_tokens {
        Some(tokens) => tokens,
        None => {
            ctx.losses.synthesized(
                join_path(path, "input_tokens"),
                "input token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    let completion_tokens = match usage.output_tokens {
        Some(tokens) => tokens,
        None => {
            ctx.losses.synthesized(
                join_path(path, "output_tokens"),
                "output token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    let prompt_tokens = input_tokens
        .saturating_add(usage.cache_read_tokens.unwrap_or(0))
        .saturating_add(usage.cache_write_total().unwrap_or(0));
    let derived_total = prompt_tokens.saturating_add(completion_tokens);
    if let Some(total) = usage.total_tokens
        && total != derived_total
    {
        ctx.losses.approximated(
            join_path(path, "total_tokens"),
            "total_tokens was recomputed from prompt and completion tokens",
            Some(&Value::Number(total.into())),
        );
    }
    let mut map = Map::new();
    map.insert("prompt_tokens".into(), Value::Number(prompt_tokens.into()));
    map.insert(
        "completion_tokens".into(),
        Value::Number(completion_tokens.into()),
    );
    map.insert("total_tokens".into(), Value::Number(derived_total.into()));

    let mut prompt_details = Map::new();
    let mut has_prompt_details = false;
    if let Some(cached) = usage.cache_read_tokens {
        prompt_details.insert("cached_tokens".into(), Value::Number(cached.into()));
        has_prompt_details = true;
    }
    if let Some(write) = usage.cache_write_total() {
        prompt_details.insert("cache_write_tokens".into(), Value::Number(write.into()));
        has_prompt_details = true;
    }
    if let Some(audio) = usage.audio_input_tokens {
        prompt_details.insert("audio_tokens".into(), Value::Number(audio.into()));
        has_prompt_details = true;
    }
    if has_prompt_details {
        map.insert(
            "prompt_tokens_details".into(),
            Value::Object(prompt_details),
        );
    }

    let mut completion_details = Map::new();
    let mut has_completion_details = false;
    if let Some(reasoning) = usage.reasoning_tokens {
        completion_details.insert("reasoning_tokens".into(), Value::Number(reasoning.into()));
        has_completion_details = true;
    }
    if let Some(audio) = usage.audio_output_tokens {
        completion_details.insert("audio_tokens".into(), Value::Number(audio.into()));
        has_completion_details = true;
    }
    if let Some(accepted) = usage.accepted_prediction_tokens {
        completion_details.insert(
            "accepted_prediction_tokens".into(),
            Value::Number(accepted.into()),
        );
        has_completion_details = true;
    }
    if let Some(rejected) = usage.rejected_prediction_tokens {
        completion_details.insert(
            "rejected_prediction_tokens".into(),
            Value::Number(rejected.into()),
        );
        has_completion_details = true;
    }
    if has_completion_details {
        map.insert(
            "completion_tokens_details".into(),
            Value::Object(completion_details),
        );
    }
    Value::Object(map)
}
