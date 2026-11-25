use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{service_tier_to_anthropic_response, stop_to_anthropic},
    ir::{Response, ServiceTier, StopReason, Usage},
    util::{
        Ctx, as_object, get_object, get_string, get_u64, join_path, required_string, type_name,
    },
};

use super::content::{BlockContext, decode_block, encode_block};

const RESPONSE_KEYS: &[&str] = &[
    "id",
    "type",
    "role",
    "model",
    "content",
    "stop_reason",
    "stop_sequence",
    "usage",
    "container",
    "stop_details",
    "diagnostics",
];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Response, Error> {
    let map = as_object(value, "", ctx)?;
    let id = required_string(map, "id", "", ctx)?;
    let model = required_string(map, "model", "", ctx)?;
    if let Some(kind) = get_string(map, "type", "", ctx)?
        && kind != "message"
    {
        ctx.losses.approximated(
            "/type",
            format!("unexpected Anthropic object type `{kind}`; parsed as a message"),
            None,
        );
    }
    if let Some(role) = get_string(map, "role", "", ctx)?
        && role != "assistant"
    {
        ctx.losses.approximated(
            "/role",
            format!("unexpected Anthropic response role `{role}`"),
            None,
        );
    }

    let content_value = map
        .get("content")
        .ok_or_else(|| ctx.invalid("/content", "missing required field"))?;
    let content = match content_value {
        Value::Array(items) => {
            let mut blocks = Vec::new();
            for (index, item) in items.iter().enumerate() {
                blocks.push(decode_block(
                    item,
                    &join_path("/content", &index.to_string()),
                    ctx,
                )?);
            }
            blocks
        }
        Value::String(_) => {
            return Err(ctx.invalid("/content", "expected array, found string"));
        }
        other => {
            return Err(ctx.invalid(
                "/content",
                format!("expected array, found {}", type_name(other)),
            ));
        }
    };

    let stop_sequence = get_string(map, "stop_sequence", "", ctx)?;
    let stop = get_string(map, "stop_reason", "", ctx)?
        .map(|reason| parse_stop_reason(&reason, "/stop_reason", ctx));
    let usage = match get_object(map, "usage", "", ctx)? {
        Some(usage) => decode_usage(usage, "/usage", ctx)?,
        None => {
            ctx.losses.synthesized(
                "/usage",
                "Anthropic response is missing usage; zero usage was emitted",
                None,
            );
            Usage::default()
        }
    };
    let service_tier = usage.service_tier;

    for field in ["container", "stop_details", "diagnostics"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("", field),
                format!("Anthropic `{field}` has no OpenAI Chat Completions representation"),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(map, RESPONSE_KEYS, "");

    Ok(Response {
        id,
        model,
        created_at: None,
        content,
        stop,
        stop_sequence,
        usage,
        service_tier,
        system_fingerprint: None,
        metadata: BTreeMap::new(),
        audio: None,
        source_message_path: String::new(),
        source_stop_path: "/stop_reason".into(),
        source_usage_path: "/usage".into(),
    })
}

pub(crate) fn parse_stop_reason(value: &str, path: &str, ctx: &mut Ctx<'_>) -> StopReason {
    match value {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "tool_use" => StopReason::ToolUse,
        "pause_turn" => StopReason::PauseTurn,
        "refusal" => StopReason::Refusal,
        "model_context_window_exceeded" => StopReason::ModelContextWindowExceeded,
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown Anthropic stop reason `{other}`"),
                None,
            );
            StopReason::Unknown(other.to_owned())
        }
    }
}

pub(crate) fn decode_usage(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Usage, Error> {
    let mut usage = Usage {
        input_tokens: get_u64(map, "input_tokens", path, ctx)?,
        output_tokens: get_u64(map, "output_tokens", path, ctx)?,
        cache_read_tokens: get_u64(map, "cache_read_input_tokens", path, ctx)?,
        cache_write_tokens: get_u64(map, "cache_creation_input_tokens", path, ctx)?,
        service_tier: get_string(map, "service_tier", path, ctx)?
            .and_then(|tier| parse_service_tier(&tier, &join_path(path, "service_tier"), ctx)),
        ..Usage::default()
    };

    if let Some(cache_creation) = get_object(map, "cache_creation", path, ctx)? {
        let creation_path = join_path(path, "cache_creation");
        usage.cache_write_5m_tokens = get_u64(
            cache_creation,
            "ephemeral_5m_input_tokens",
            &creation_path,
            ctx,
        )?;
        usage.cache_write_1h_tokens = get_u64(
            cache_creation,
            "ephemeral_1h_input_tokens",
            &creation_path,
            ctx,
        )?;
        ctx.unknown_fields(
            cache_creation,
            &["ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens"],
            &creation_path,
        );
    }
    if let Some(details) = get_object(map, "output_tokens_details", path, ctx)? {
        let details_path = join_path(path, "output_tokens_details");
        usage.reasoning_tokens = get_u64(details, "thinking_tokens", &details_path, ctx)?;
        ctx.unknown_fields(details, &["thinking_tokens"], &details_path);
    }
    if let Some(tool_use) = get_object(map, "server_tool_use", path, ctx)? {
        let tool_path = join_path(path, "server_tool_use");
        usage.web_search_requests = get_u64(tool_use, "web_search_requests", &tool_path, ctx)?;
        usage.web_fetch_requests = get_u64(tool_use, "web_fetch_requests", &tool_path, ctx)?;
        ctx.unknown_fields(
            tool_use,
            &["web_search_requests", "web_fetch_requests"],
            &tool_path,
        );
    }
    for field in ["inference_geo", "speed"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!("Anthropic usage field `{field}` has no OpenAI equivalent"),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        map,
        &[
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "service_tier",
            "cache_creation",
            "output_tokens_details",
            "server_tool_use",
            "inference_geo",
            "speed",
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
        "standard" => Some(ServiceTier::Standard),
        "priority" => Some(ServiceTier::Priority),
        "batch" => Some(ServiceTier::Batch),
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown Anthropic service tier `{other}`"),
                None,
            );
            None
        }
    }
}

pub(crate) fn encode(response: &Response, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    if response.created_at.is_some() {
        ctx.losses.dropped(
            crate::util::source_path(ctx.from, "created", "created", "created_at"),
            "Anthropic response messages have no creation timestamp",
            None,
        );
    }
    if response.system_fingerprint.is_some() {
        ctx.losses.dropped(
            "/system_fingerprint",
            "Anthropic response messages have no system fingerprint",
            None,
        );
    }
    if !response.metadata.is_empty() {
        let metadata = response
            .metadata
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect::<Map<String, Value>>();
        ctx.losses.dropped(
            "/metadata",
            "Anthropic responses have no metadata object",
            Some(&Value::Object(metadata)),
        );
    }
    if response.audio.is_some() {
        ctx.losses.dropped(
            join_path(&response.source_message_path, "audio"),
            "Anthropic Messages has no audio output",
            None,
        );
    }
    let content_path = join_path(&response.source_message_path, "content");
    let mut content = Vec::new();
    for (index, block) in response.content.iter().enumerate() {
        let fallback = join_path(&content_path, &index.to_string());
        if let Some(value) = encode_block(block, &fallback, BlockContext::ResponseAssistant, ctx) {
            content.push(value);
        }
    }
    if content.is_empty() {
        ctx.losses.synthesized(
            &content_path,
            "all response content was dropped; an empty text block was inserted to keep the message valid",
            None,
        );
        content.push(json!({"type": "text", "text": ""}));
    }

    let stop_reason = match &response.stop {
        Some(stop) => stop_to_anthropic(stop, &response.source_stop_path, ctx),
        None => {
            ctx.losses.synthesized(
                &response.source_stop_path,
                "OpenAI response has no finish reason; `end_turn` was synthesized",
                None,
            );
            "end_turn".into()
        }
    };
    if response
        .stop
        .as_ref()
        .is_some_and(|stop| !matches!(stop, StopReason::StopSequence))
        && response.stop_sequence.is_some()
    {
        ctx.losses.dropped(
            join_path(&response.source_message_path, "stop_sequence"),
            "stop_sequence is only meaningful for an Anthropic `stop_sequence` stop reason",
            None,
        );
    }

    let usage = encode_usage(&response.usage, response, &response.source_usage_path, ctx);

    let mut map = Map::new();
    map.insert("id".into(), Value::String(response.id.clone()));
    map.insert("type".into(), Value::String("message".into()));
    map.insert("role".into(), Value::String("assistant".into()));
    map.insert("model".into(), Value::String(response.model.clone()));
    map.insert("content".into(), Value::Array(content));
    map.insert("stop_reason".into(), Value::String(stop_reason));
    map.insert(
        "stop_sequence".into(),
        response
            .stop_sequence
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert("usage".into(), usage);
    Ok(Value::Object(map))
}

fn encode_usage(usage: &Usage, response: &Response, path: &str, ctx: &mut Ctx<'_>) -> Value {
    if let Some(tokens) = usage.audio_input_tokens {
        ctx.losses.dropped(
            join_path(path, "prompt_tokens_details/audio_tokens"),
            "Anthropic usage has no audio token counters",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.audio_output_tokens {
        ctx.losses.dropped(
            join_path(path, "completion_tokens_details/audio_tokens"),
            "Anthropic usage has no audio token counters",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.accepted_prediction_tokens {
        ctx.losses.dropped(
            join_path(path, "completion_tokens_details/accepted_prediction_tokens"),
            "Anthropic usage has no prediction token counters",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.rejected_prediction_tokens {
        ctx.losses.dropped(
            join_path(path, "completion_tokens_details/rejected_prediction_tokens"),
            "Anthropic usage has no prediction token counters",
            Some(&Value::Number(tokens.into())),
        );
    }

    if usage.cache_write_30m_tokens.is_some() || usage.cache_write_12h_tokens.is_some() {
        let cache_path = match ctx.from {
            crate::Format::OpenAiResponses => {
                join_path(path, "input_tokens_details/cache_write_tokens_details")
            }
            _ => join_path(path, "cache_creation"),
        };
        ctx.losses.dropped(
            cache_path,
            "Anthropic cache-write TTL breakdown only supports 5m and 1h retention",
            None,
        );
    }

    let input_tokens = match usage.input_tokens {
        Some(input) => input,
        None => {
            ctx.losses.synthesized(
                join_path(path, "input_tokens"),
                "input token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    let output_tokens = match usage.output_tokens {
        Some(output) => output,
        None => {
            ctx.losses.synthesized(
                join_path(path, "output_tokens"),
                "output token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    if let Some(total) = usage.total_tokens {
        let derived = input_tokens
            .saturating_add(usage.cache_read_tokens.unwrap_or(0))
            .saturating_add(usage.cache_write_total().unwrap_or(0))
            .saturating_add(output_tokens);
        if total != derived {
            ctx.losses.approximated(
                join_path(path, "total_tokens"),
                "total_tokens was recomputed from input and output tokens",
                Some(&Value::Number(total.into())),
            );
        }
    }

    let mut map = Map::new();
    map.insert("input_tokens".into(), Value::Number(input_tokens.into()));
    map.insert("output_tokens".into(), Value::Number(output_tokens.into()));
    if let Some(cache_read) = usage.cache_read_tokens {
        map.insert(
            "cache_read_input_tokens".into(),
            Value::Number(cache_read.into()),
        );
    }
    if let Some(cache_write) = usage.cache_write_total() {
        map.insert(
            "cache_creation_input_tokens".into(),
            Value::Number(cache_write.into()),
        );
    }
    if usage.cache_write_5m_tokens.is_some() || usage.cache_write_1h_tokens.is_some() {
        let mut creation = Map::new();
        if let Some(value) = usage.cache_write_5m_tokens {
            creation.insert(
                "ephemeral_5m_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        if let Some(value) = usage.cache_write_1h_tokens {
            creation.insert(
                "ephemeral_1h_input_tokens".into(),
                Value::Number(value.into()),
            );
        }
        map.insert("cache_creation".into(), Value::Object(creation));
    }
    if let Some(reasoning) = usage.reasoning_tokens {
        let mut details = Map::new();
        details.insert("thinking_tokens".into(), Value::Number(reasoning.into()));
        map.insert("output_tokens_details".into(), Value::Object(details));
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
    if let Some(tier) = response.service_tier.or(usage.service_tier) {
        map.insert(
            "service_tier".into(),
            Value::String(
                service_tier_to_anthropic_response(
                    tier,
                    &crate::util::source_path(
                        ctx.from,
                        "usage/service_tier",
                        "service_tier",
                        "service_tier",
                    ),
                    ctx,
                )
                .into(),
            ),
        );
    }
    Value::Object(map)
}
