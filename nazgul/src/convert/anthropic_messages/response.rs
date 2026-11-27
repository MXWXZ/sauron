use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{service_tier_to_anthropic_response, stop_to_anthropic},
    ir::{
        Block, CacheDiagnostics, CacheDiagnosticsKind, CacheMissReason, Response, ServiceTier,
        StopReason, Usage,
    },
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
    let (usage, usage_synthesized) = match get_object(map, "usage", "", ctx)? {
        Some(usage) => (decode_usage(usage, "/usage", ctx)?, false),
        None => {
            ctx.losses.synthesized(
                "/usage",
                "Anthropic response is missing usage; zero usage was emitted",
                None,
            );
            (Usage::default(), true)
        }
    };
    let service_tier = usage.service_tier;
    let cache_diagnostics = decode_cache_diagnostics(map, "", ctx)?;

    for field in ["container", "stop_details"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("", field),
                format!("Anthropic `{field}` has no {} representation", ctx.to),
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
        usage_synthesized,
        service_tier,
        system_fingerprint: None,
        metadata: BTreeMap::new(),
        audio: None,
        source_message_path: String::new(),
        source_stop_path: "/stop_reason".into(),
        source_usage_path: "/usage".into(),
        reasoning: None,
        moderation: None,
        cache_diagnostics,
    })
}

/// Decode the response-level Anthropic `diagnostics` object into the IR.
pub(crate) fn decode_cache_diagnostics(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<CacheDiagnostics>, Error> {
    let Some(diagnostics) = get_object(map, "diagnostics", path, ctx)? else {
        return Ok(None);
    };
    let diagnostics_path = join_path(path, "diagnostics");
    let Some(reason) = diagnostics
        .get("cache_miss_reason")
        .filter(|value| !value.is_null())
    else {
        // A null reason means the comparison is still pending.
        ctx.unknown_fields(diagnostics, &["cache_miss_reason"], &diagnostics_path);
        return Ok(Some(CacheDiagnostics {
            kind: CacheDiagnosticsKind::Pending,
            source_path: diagnostics_path,
        }));
    };
    let reason_path = join_path(&diagnostics_path, "cache_miss_reason");
    let Some(reason_map) = reason.as_object() else {
        ctx.losses.invalid(
            &reason_path,
            "Anthropic `cache_miss_reason` must be an object",
            Some(reason),
        );
        return Ok(None);
    };
    let kind = match get_string(reason_map, "type", &reason_path, ctx)?.as_deref() {
        Some("messages_changed") => CacheDiagnosticsKind::Miss {
            reason: CacheMissReason::MessagesChanged,
            cache_missed_tokens: get_u64(
                reason_map,
                "cache_missed_input_tokens",
                &reason_path,
                ctx,
            )?,
            comparison_reusable_tokens: None,
        },
        Some("model_changed") => CacheDiagnosticsKind::Miss {
            reason: CacheMissReason::ModelChanged,
            cache_missed_tokens: get_u64(
                reason_map,
                "cache_missed_input_tokens",
                &reason_path,
                ctx,
            )?,
            comparison_reusable_tokens: None,
        },
        Some("system_changed") => CacheDiagnosticsKind::Miss {
            reason: CacheMissReason::SystemChanged,
            cache_missed_tokens: get_u64(
                reason_map,
                "cache_missed_input_tokens",
                &reason_path,
                ctx,
            )?,
            comparison_reusable_tokens: None,
        },
        Some("tools_changed") => CacheDiagnosticsKind::Miss {
            reason: CacheMissReason::ToolsChanged,
            cache_missed_tokens: get_u64(
                reason_map,
                "cache_missed_input_tokens",
                &reason_path,
                ctx,
            )?,
            comparison_reusable_tokens: None,
        },
        Some("previous_message_not_found") => CacheDiagnosticsKind::ComparisonResponseNotFound,
        Some("unavailable") => CacheDiagnosticsKind::Unavailable,
        Some(other) => {
            ctx.losses.dropped(
                &reason_path,
                format!("unknown Anthropic cache miss reason `{other}`"),
                Some(reason),
            );
            return Ok(None);
        }
        None => return Ok(None),
    };
    ctx.unknown_fields(
        reason_map,
        &["type", "cache_missed_input_tokens"],
        &reason_path,
    );
    Ok(Some(CacheDiagnostics {
        kind,
        source_path: diagnostics_path,
    }))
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
    usage.speed = match get_string(map, "speed", path, ctx)?.as_deref() {
        Some("standard") => Some(crate::ir::Speed::Standard),
        Some("fast") => Some(crate::ir::Speed::Fast),
        Some(other) => {
            ctx.losses.dropped(
                join_path(path, "speed"),
                format!("unknown Anthropic usage speed `{other}`"),
                None,
            );
            None
        }
        None => None,
    };
    if let Some(value) = map.get("inference_geo").filter(|value| !value.is_null()) {
        ctx.losses.dropped(
            join_path(path, "inference_geo"),
            "Anthropic usage field `inference_geo` has no OpenAI equivalent",
            Some(value),
        );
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
    let mut seen_tool_ids = std::collections::HashSet::new();
    for (index, block) in response.content.iter().enumerate() {
        let fallback = join_path(&content_path, &index.to_string());
        if let Block::ToolUse(tool) = block
            && !seen_tool_ids.insert(tool.id.clone())
        {
            ctx.losses.dropped(
                block.source_path_or(&fallback),
                format!(
                    "duplicate tool_use id `{}`; Anthropic responses require unique tool_use ids, so this block was dropped",
                    tool.id
                ),
                Some(&Value::String(tool.id.clone())),
            );
            continue;
        }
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

    let has_tool_use = content
        .iter()
        .any(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"));
    let stop_reason = match &response.stop {
        Some(stop) => {
            let stop = crate::convert::reconcile_stop_with_tools(
                stop,
                has_tool_use,
                &response.source_stop_path,
                ctx,
            );
            stop_to_anthropic(&stop, &response.source_stop_path, ctx)
        }
        None => {
            let (stop, description) = if has_tool_use {
                (
                    StopReason::ToolUse,
                    "OpenAI response has no finish reason; `tool_use` was synthesized from the tool content",
                )
            } else {
                (
                    StopReason::EndTurn,
                    "OpenAI response has no finish reason; `end_turn` was synthesized",
                )
            };
            ctx.losses
                .synthesized(&response.source_stop_path, description, None);
            stop_to_anthropic(&stop, &response.source_stop_path, ctx)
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
    if let Some(diagnostics) = &response.cache_diagnostics {
        encode_cache_diagnostics(diagnostics, &mut map, ctx);
    }
    if let Some(moderation) = &response.moderation {
        ctx.losses.dropped(
            "/moderation",
            "moderation results have no Anthropic Messages representation",
            Some(moderation),
        );
    }
    if let Some(reasoning) = &response.reasoning {
        ctx.losses.dropped(
            "/reasoning",
            "Responses response reasoning configuration has no Anthropic Messages representation",
            Some(reasoning),
        );
    }
    Ok(Value::Object(map))
}

fn encode_cache_diagnostics(
    diagnostics: &CacheDiagnostics,
    map: &mut Map<String, Value>,
    ctx: &mut Ctx<'_>,
) {
    let path = &diagnostics.source_path;
    let reason = match &diagnostics.kind {
        CacheDiagnosticsKind::Pending => Value::Null,
        CacheDiagnosticsKind::Hit => {
            ctx.losses.dropped(
                path,
                "Anthropic cache diagnostics only report misses; the cache hit was dropped",
                None,
            );
            return;
        }
        CacheDiagnosticsKind::ComparisonResponseNotFound => {
            json!({"type": "previous_message_not_found"})
        }
        CacheDiagnosticsKind::Unavailable => json!({"type": "unavailable"}),
        CacheDiagnosticsKind::Miss {
            reason,
            cache_missed_tokens,
            comparison_reusable_tokens,
        } => {
            if comparison_reusable_tokens.is_some() {
                ctx.losses.dropped(
                    join_path(path, "comparison_reusable_tokens"),
                    "Anthropic cache diagnostics have no reusable-prefix token count",
                    None,
                );
            }
            let (target, approximated) = match reason {
                CacheMissReason::MessagesChanged => ("messages_changed", false),
                CacheMissReason::ModelChanged => ("model_changed", false),
                CacheMissReason::SystemChanged => ("system_changed", false),
                CacheMissReason::ToolsChanged => ("tools_changed", false),
                CacheMissReason::InputChanged => ("messages_changed", true),
                CacheMissReason::ServiceTierChanged => ("model_changed", true),
                CacheMissReason::PromptCacheKeyChanged
                | CacheMissReason::TextFormatChanged
                | CacheMissReason::ReasoningEffortChanged
                | CacheMissReason::VerbosityChanged
                | CacheMissReason::ContextCompacted => ("messages_changed", true),
            };
            if approximated {
                ctx.losses.approximated(
                    join_path(path, "reason"),
                    format!(
                        "Responses cache miss reason `{reason:?}` has no Anthropic equivalent; it was reported as `{target}`"
                    ),
                    None,
                );
            }
            let tokens = match cache_missed_tokens {
                Some(tokens) => *tokens,
                None => {
                    ctx.losses.synthesized(
                        join_path(path, "cache_missed_tokens"),
                        "the cache miss token count was unavailable; 0 was emitted",
                        None,
                    );
                    0
                }
            };
            json!({"type": target, "cache_missed_input_tokens": tokens})
        }
    };
    map.insert("diagnostics".into(), json!({"cache_miss_reason": reason}));
}

/// Build Anthropic `usage.server_tool_use`; both counters are required, so a
/// missing one is zero-filled and reported as synthesized.
pub(crate) fn encode_server_tool_use(usage: &Usage, ctx: &mut Ctx<'_>) -> Option<Value> {
    if usage.web_search_requests.is_none() && usage.web_fetch_requests.is_none() {
        return None;
    }
    let web_search = usage.web_search_requests.unwrap_or_else(|| {
        ctx.losses.synthesized(
            "/usage/server_tool_use/web_search_requests",
            "Anthropic requires `web_search_requests` in `server_tool_use`; the unavailable counter was reported as 0",
            None,
        );
        0
    });
    let web_fetch = usage.web_fetch_requests.unwrap_or_else(|| {
        ctx.losses.synthesized(
            "/usage/server_tool_use/web_fetch_requests",
            "Anthropic requires `web_fetch_requests` in `server_tool_use`; the unavailable counter was reported as 0",
            None,
        );
        0
    });
    Some(json!({
        "web_search_requests": web_search,
        "web_fetch_requests": web_fetch
    }))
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
    if let Some(tool_use) = encode_server_tool_use(usage, ctx) {
        map.insert("server_tool_use".into(), tool_use);
    }
    if let Some(speed) = usage.speed {
        map.insert(
            "speed".into(),
            Value::String(
                match speed {
                    crate::ir::Speed::Standard => "standard",
                    crate::ir::Speed::Fast => "fast",
                }
                .into(),
            ),
        );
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
