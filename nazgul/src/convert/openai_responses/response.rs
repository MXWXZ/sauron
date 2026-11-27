use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::{
    Error,
    ir::{
        Block, CacheDiagnostics, CacheDiagnosticsKind, CacheMissReason, Response, StopReason, Usage,
    },
    util::{
        Ctx, as_array, as_object, get_array, get_object, get_string, get_u64, join_path,
        required_string,
    },
};

use super::content::{encode_output_content_parts, encode_tool_output};
use super::items;
use super::request::{decode_reasoning_item, decode_tool_call_item, decode_tool_output_item};
use crate::convert::openai_chat::response::parse_service_tier;

pub(crate) const RESPONSE_KEYS: &[&str] = &[
    "id",
    "object",
    "created_at",
    "completed_at",
    "status",
    "error",
    "incomplete_details",
    "instructions",
    "max_output_tokens",
    "model",
    "output",
    "parallel_tool_calls",
    "previous_response_id",
    "reasoning",
    "store",
    "temperature",
    "text",
    "tool_choice",
    "tools",
    "top_p",
    "truncation",
    "usage",
    "user",
    "metadata",
    "service_tier",
    "tool_usage",
    "prompt_cache_options",
    "prompt_cache_diagnostics",
    "background",
    "conversation",
    "input_transformations",
    "output_text",
    "access_programs",
    "image",
    "moderation",
    "max_tool_calls",
    "prompt_cache_key",
    "prompt_cache_retention",
    "safety_identifier",
    "top_logprobs",
    "content_filters",
    "frequency_penalty",
    "presence_penalty",
];
const MESSAGE_KEYS: &[&str] = &["id", "type", "role", "content", "phase", "status"];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Response, Error> {
    let map = as_object(value, "", ctx)?;
    let id = required_string(map, "id", "", ctx)?;
    let model = required_string(map, "model", "", ctx)?;
    if let Some(kind) = get_string(map, "object", "", ctx)?
        && kind != "response"
    {
        ctx.losses.approximated(
            "/object",
            format!("unexpected Responses object type `{kind}`; parsed as a response"),
            None,
        );
    }
    let created_at = crate::util::get_i64_lossy(map, "created_at", "", ctx)?;
    let status = get_string(map, "status", "", ctx)?;
    let incomplete_reason = match get_object(map, "incomplete_details", "", ctx)? {
        Some(details) => get_string(details, "reason", "/incomplete_details", ctx)?,
        None => None,
    };
    if let Some(error) = map.get("error").filter(|value| !value.is_null()) {
        ctx.losses.dropped(
            "/error",
            "a non-failed Responses response carries an error object; it was ignored",
            Some(error),
        );
    }
    let service_tier = get_string(map, "service_tier", "", ctx)?
        .and_then(|tier| parse_service_tier(&tier, "/service_tier", ctx));

    let output = get_array(map, "output", "", ctx)?
        .ok_or_else(|| ctx.invalid("/output", "missing required field"))?;
    let mut content = Vec::new();
    let mut source_message_path = String::new();
    for (index, item) in output.iter().enumerate() {
        let path = format!("/output/{index}");
        if source_message_path.is_empty()
            && item.get("type").and_then(Value::as_str) == Some("message")
        {
            source_message_path = path.clone();
        }
        content.extend(decode_item(item, &path, ctx)?);
    }

    let has_tool_use = content
        .iter()
        .any(|block| matches!(block, Block::ToolUse(_)));
    let stop = Some(stop_from_response(
        status.as_deref(),
        incomplete_reason.as_deref(),
        has_tool_use,
        "",
        ctx,
    ));
    let (mut usage, usage_synthesized) = match get_object(map, "usage", "", ctx)? {
        Some(usage) => (decode_usage(usage, "/usage", ctx)?, false),
        None => {
            ctx.losses.synthesized(
                "/usage",
                "Responses response is missing usage; zero usage was emitted",
                None,
            );
            (Usage::default(), true)
        }
    };
    decode_tool_usage(map, "", &mut usage, ctx)?;
    let cache_diagnostics = decode_cache_diagnostics(map, "", ctx)?;
    let mut metadata = BTreeMap::new();
    if let Some(value) = get_object(map, "metadata", "", ctx)? {
        for (key, value) in value {
            if let Some(value) = value.as_str() {
                metadata.insert(key.clone(), value.to_owned());
            } else if !value.is_null() {
                ctx.losses.invalid(
                    crate::util::join_key("/metadata", key),
                    "Responses metadata values must be strings",
                    Some(value),
                );
            }
        }
    }
    report_unrepresented_fields(map, "", ctx);
    ctx.unknown_fields(map, RESPONSE_KEYS, "");

    Ok(Response {
        id,
        model,
        created_at,
        content,
        stop,
        stop_sequence: None,
        usage,
        usage_synthesized,
        service_tier,
        system_fingerprint: None,
        metadata,
        audio: None,
        source_message_path,
        source_stop_path: "/status".into(),
        source_usage_path: "/usage".into(),
        reasoning: map
            .get("reasoning")
            .filter(|value| {
                value
                    .as_object()
                    .is_some_and(|object| object.values().any(|field| !field.is_null()))
            })
            .cloned(),
        moderation: map
            .get("moderation")
            .filter(|value| !value.is_null())
            .cloned(),
        cache_diagnostics,
    })
}

pub(crate) fn report_stream_response_fields(map: &Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(value) = map
        .get("prompt_cache_diagnostics")
        .filter(|value| !value.is_null())
    {
        ctx.losses.dropped(
            "/response/prompt_cache_diagnostics",
            format!(
                "streaming {} responses cannot carry prompt cache diagnostics after the stream starts",
                ctx.to
            ),
            Some(value),
        );
    }
    report_unrepresented_fields(map, "/response", ctx);
    if map.get("metadata").is_some_and(|value| {
        value
            .as_object()
            .is_some_and(|metadata| !metadata.is_empty())
    }) {
        ctx.losses.dropped(
            "/response/metadata",
            "streaming response chunks in the target protocol have no metadata object",
            map.get("metadata"),
        );
    }
    for field in ["reasoning", "moderation"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            if field == "moderation" && ctx.to != crate::Format::AnthropicMessages {
                continue;
            }
            if field == "reasoning"
                && value
                    .as_object()
                    .is_some_and(|object| object.values().all(Value::is_null))
            {
                continue;
            }
            ctx.losses.dropped(
                join_path("/response", field),
                format!("field `{field}` has no representation in {}", ctx.to),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(map, RESPONSE_KEYS, "/response");
}

pub(crate) fn report_unrepresented_fields(map: &Map<String, Value>, base: &str, ctx: &mut Ctx<'_>) {
    for field in [
        "access_programs",
        "background",
        "completed_at",
        "content_filters",
        "conversation",
        "frequency_penalty",
        "image",
        "input_transformations",
        "instructions",
        "max_output_tokens",
        "max_tool_calls",
        "parallel_tool_calls",
        "presence_penalty",
        "previous_response_id",
        "prompt_cache_key",
        "prompt_cache_options",
        "prompt_cache_retention",
        "safety_identifier",
        "store",
        "temperature",
        "text",
        "tool_choice",
        "tools",
        "top_logprobs",
        "top_p",
        "truncation",
        "user",
    ] {
        let Some(value) = map.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let meaningful = match field {
            "background" => value.as_bool() != Some(false),
            "content_filters" => true,
            "frequency_penalty" | "presence_penalty" => value.as_f64() != Some(0.0),
            "input_transformations" => value.as_array().is_some_and(|items| !items.is_empty()),
            "instructions" => match value {
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty(),
                _ => true,
            },
            "parallel_tool_calls" => value.as_bool() != Some(true),
            "store" => value.as_bool() != Some(false),
            "temperature" | "top_p" => value.as_f64() != Some(1.0),
            "text" => !is_default_text(value),
            "tool_choice" => value.as_str() != Some("auto"),
            "tools" => value.as_array().is_some_and(|items| !items.is_empty()),
            "top_logprobs" => value.as_u64() != Some(0),
            "truncation" => value.as_str() != Some("disabled"),
            _ => true,
        };
        if meaningful {
            ctx.losses.dropped(
                join_path(base, field),
                format!("field `{field}` has no representation in {}", ctx.to),
                Some(value),
            );
        }
    }
}

fn is_default_text(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    let format_is_text = map
        .get("format")
        .and_then(Value::as_object)
        .and_then(|format| format.get("type"))
        .and_then(Value::as_str)
        == Some("text");
    let verbosity_is_null = map.get("verbosity").is_none_or(Value::is_null);
    format_is_text && verbosity_is_null
}

/// Report the fields of a failed Responses object that are discarded when it
/// is reduced to an error envelope. Default/null/empty fields are not losses.
pub(crate) fn report_failed_response_fields(
    map: &Map<String, Value>,
    base: &str,
    ctx: &mut Ctx<'_>,
) {
    report_unrepresented_fields(map, base, ctx);
    for field in [
        "id",
        "model",
        "created_at",
        "status",
        "output",
        "incomplete_details",
        "service_tier",
        "moderation",
    ] {
        let Some(value) = map.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let meaningful = match field {
            "output" => value.as_array().is_some_and(|items| !items.is_empty()),
            _ => true,
        };
        if meaningful {
            ctx.losses.dropped(
                join_path(base, field),
                format!("field `{field}` has no representation in {}", ctx.to),
                Some(value),
            );
        }
    }
    if let Some(metadata) = map
        .get("metadata")
        .and_then(Value::as_object)
        .filter(|metadata| !metadata.is_empty())
    {
        ctx.losses.dropped(
            join_path(base, "metadata"),
            format!("field `metadata` has no representation in {}", ctx.to),
            Some(&Value::Object(metadata.clone())),
        );
    }
    if let Some(usage) = map
        .get("usage")
        .and_then(Value::as_object)
        .filter(|usage| !usage.is_empty())
    {
        ctx.losses.dropped(
            join_path(base, "usage"),
            format!("field `usage` has no representation in {}", ctx.to),
            Some(&Value::Object(usage.clone())),
        );
    }
}

/// Derive a target stop reason from the Responses status fields; shared by the
/// non-streaming decoder and the streaming transcoders.
pub(crate) fn stop_from_response(
    status: Option<&str>,
    incomplete_reason: Option<&str>,
    has_tool_use: bool,
    path_prefix: &str,
    ctx: &mut Ctx<'_>,
) -> StopReason {
    let status_path = join_path(path_prefix, "status");
    let reason_path = join_path(path_prefix, "incomplete_details/reason");
    match status {
        None => {
            ctx.losses.synthesized(
                &status_path,
                "Responses response has no status; a stop reason was synthesized from its output",
                None,
            );
            if has_tool_use {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            }
        }
        Some("completed") => {
            if has_tool_use {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            }
        }
        Some("incomplete") => match incomplete_reason {
            Some("max_output_tokens") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::ContentFilter,
            Some("max_messages") => {
                ctx.losses.approximated(
                    &reason_path,
                    "Responses `max_messages` mapped to a max-tokens stop",
                    None,
                );
                StopReason::MaxTokens
            }
            Some("steered") => {
                ctx.losses.approximated(
                    &reason_path,
                    "Responses `steered` has no target stop reason; mapped to an unknown stop",
                    None,
                );
                StopReason::Unknown("steered".into())
            }
            Some(other) => {
                ctx.losses.dropped(
                    &reason_path,
                    format!("unknown Responses incomplete reason `{other}`"),
                    None,
                );
                StopReason::Unknown(other.to_owned())
            }
            None => {
                ctx.losses.synthesized(
                    &reason_path,
                    "incomplete Responses response has no reason; a max-tokens stop was synthesized",
                    None,
                );
                StopReason::MaxTokens
            }
        },
        Some("failed") => {
            ctx.losses.approximated(
                &status_path,
                "failed Responses response without an error object mapped to an unknown stop",
                None,
            );
            StopReason::Unknown("failed".into())
        }
        Some(other) => {
            ctx.losses.approximated(
                &status_path,
                format!("Responses status `{other}` has no target stop reason"),
                None,
            );
            StopReason::Unknown(other.to_owned())
        }
    }
}

fn decode_item(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Vec<Block>, Error> {
    let map = as_object(value, path, ctx)?;
    if let Some(id) = map.get("id").filter(|id| !id.is_null()) {
        ctx.losses.dropped(
            join_path(path, "id"),
            format!(
                "Responses output item id has no representation in {}",
                ctx.to
            ),
            Some(id),
        );
    }
    let kind = required_string(map, "type", path, ctx)?;
    match kind.as_str() {
        "message" => decode_message_item(map, path, ctx),
        "reasoning" => Ok(decode_reasoning_item(map, path, ctx)?.into_iter().collect()),
        "function_call" | "custom_tool_call" => {
            Ok(vec![decode_tool_call_item(map, &kind, path, ctx)?])
        }
        "function_call_output" | "custom_tool_call_output" => {
            Ok(decode_tool_output_item(map, path, ctx)?
                .into_iter()
                .collect())
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("Responses output item type `{other}` has no target representation"),
                Some(value),
            );
            Ok(Vec::new())
        }
    }
}

fn decode_message_item(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    if let Some(role) = get_string(map, "role", path, ctx)?
        && role != "assistant"
    {
        ctx.losses.approximated(
            join_path(path, "role"),
            format!("unexpected response role `{role}`; emitted as assistant content"),
            None,
        );
    }
    if let Some(phase) = get_string(map, "phase", path, ctx)? {
        ctx.losses.dropped(
            join_path(path, "phase"),
            format!(
                "Responses message phase `{phase}` has no representation in the target protocol"
            ),
            map.get("phase"),
        );
    }
    let content = map
        .get("content")
        .ok_or_else(|| ctx.invalid(path, "message item is missing `content`"))?;
    let parts = as_array(content, &join_path(path, "content"), ctx)?;
    let mut blocks = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let part_path = join_path(&join_path(path, "content"), &index.to_string());
        let part = as_object(part, &part_path, ctx)?;
        let kind = required_string(part, "type", &part_path, ctx)?;
        match kind.as_str() {
            "output_text" => {
                let text = required_string(part, "text", &part_path, ctx)?;
                let logprobs = match part.get("logprobs").filter(|value| !value.is_null()) {
                    Some(value) => {
                        as_array(value, &join_path(&part_path, "logprobs"), ctx)?.clone()
                    }
                    None => Vec::new(),
                };
                let annotations = crate::convert::annotations::decode_responses(
                    part.get("annotations"),
                    &join_path(&part_path, "annotations"),
                    ctx,
                );
                let annotations_path = join_path(&part_path, "annotations");
                ctx.unknown_fields(
                    part,
                    &["type", "text", "annotations", "logprobs"],
                    &part_path,
                );
                blocks.push(Block::Text(crate::ir::TextBlock {
                    text,
                    cache_control: None,
                    citations: Vec::new(),
                    annotations,
                    annotations_path,
                    logprobs,
                    logprobs_path: join_path(&part_path, "logprobs"),
                    source_path: part_path,
                }));
            }
            "refusal" => {
                let text = required_string(part, "refusal", &part_path, ctx)?;
                ctx.unknown_fields(part, &["type", "refusal"], &part_path);
                blocks.push(Block::Refusal(crate::ir::RefusalBlock {
                    text,
                    source_path: part_path,
                }));
            }
            other => {
                ctx.losses.dropped(
                    &part_path,
                    format!(
                        "Responses message content part `{other}` has no target representation"
                    ),
                    Some(&Value::Object(part.clone())),
                );
            }
        }
    }
    ctx.unknown_fields(map, MESSAGE_KEYS, path);
    Ok(blocks)
}

pub(crate) fn decode_usage(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Usage, Error> {
    let input_tokens = get_u64(map, "input_tokens", path, ctx)?;
    let output_tokens = get_u64(map, "output_tokens", path, ctx)?;
    let total_tokens = get_u64(map, "total_tokens", path, ctx)?;
    let mut usage = Usage {
        output_tokens,
        total_tokens,
        ..Usage::default()
    };

    if let Some(details) = get_object(map, "input_tokens_details", path, ctx)? {
        let details_path = join_path(path, "input_tokens_details");
        usage.cache_read_tokens = get_u64(details, "cached_tokens", &details_path, ctx)?;
        usage.cache_write_tokens = get_u64(details, "cache_write_tokens", &details_path, ctx)?;
        if let Some(write) = get_object(details, "cache_write_tokens_details", &details_path, ctx)?
        {
            let write_path = join_path(&details_path, "cache_write_tokens_details");
            usage.cache_write_30m_tokens = get_u64(write, "ttl_30m_tokens", &write_path, ctx)?;
            usage.cache_write_12h_tokens = get_u64(write, "ttl_12h_tokens", &write_path, ctx)?;
            ctx.unknown_fields(write, &["ttl_30m_tokens", "ttl_12h_tokens"], &write_path);
        }
        ctx.unknown_fields(
            details,
            &[
                "cached_tokens",
                "cache_write_tokens",
                "cache_write_tokens_details",
            ],
            &details_path,
        );
    }
    if let Some(details) = get_object(map, "output_tokens_details", path, ctx)? {
        let details_path = join_path(path, "output_tokens_details");
        usage.reasoning_tokens = get_u64(details, "reasoning_tokens", &details_path, ctx)?;
        ctx.unknown_fields(details, &["reasoning_tokens"], &details_path);
    }

    let cache_total = usage
        .cache_read_tokens
        .unwrap_or(0)
        .saturating_add(usage.cache_write_total().unwrap_or(0));
    usage.input_tokens = input_tokens.map(|input| input.saturating_sub(cache_total));
    if let Some(input) = input_tokens
        && input < cache_total
    {
        ctx.losses.invalid(
            path,
            "input_tokens is smaller than the cached/cache-write token counts",
            None,
        );
    }
    ctx.unknown_fields(
        map,
        &[
            "input_tokens",
            "input_tokens_details",
            "output_tokens",
            "output_tokens_details",
            "total_tokens",
        ],
        path,
    );
    Ok(usage)
}

/// Read the response-level `tool_usage` object into the IR usage. The
/// Responses web-search counter maps onto `server_tool_use.web_search_requests`
/// in the Anthropic protocol; image-generation counters have no IR field.
pub(crate) fn decode_tool_usage(
    map: &Map<String, Value>,
    path: &str,
    usage: &mut Usage,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    let Some(tool_usage) = get_object(map, "tool_usage", path, ctx)? else {
        return Ok(());
    };
    let tool_path = join_path(path, "tool_usage");
    if let Some(web) = get_object(tool_usage, "web_search", &tool_path, ctx)? {
        let web_path = join_path(&tool_path, "web_search");
        usage.web_search_requests = get_u64(web, "num_requests", &web_path, ctx)?;
        ctx.unknown_fields(web, &["num_requests"], &web_path);
    }
    if let Some(image) = get_object(tool_usage, "image_gen", &tool_path, ctx)?
        && image_gen_usage_is_nonzero(image)
    {
        ctx.losses.dropped(
            join_path(&tool_path, "image_gen"),
            format!(
                "image-generation token usage has no representation in {}",
                ctx.to
            ),
            Some(&Value::Object(image.clone())),
        );
    }
    ctx.unknown_fields(tool_usage, &["image_gen", "web_search"], &tool_path);
    Ok(())
}

fn image_gen_usage_is_nonzero(map: &Map<String, Value>) -> bool {
    map.values().any(|value| match value {
        Value::Number(number) => number.as_u64().is_none_or(|value| value != 0),
        Value::Object(nested) => image_gen_usage_is_nonzero(nested),
        _ => false,
    })
}

/// Decode the response-level `prompt_cache_diagnostics` object into the IR.
fn decode_cache_diagnostics(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<CacheDiagnostics>, Error> {
    let Some(value) = map
        .get("prompt_cache_diagnostics")
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    let diagnostics_path = join_path(path, "prompt_cache_diagnostics");
    let Some(object) = value.as_object() else {
        ctx.losses.invalid(
            &diagnostics_path,
            "`prompt_cache_diagnostics` must be an object",
            Some(value),
        );
        return Ok(None);
    };
    let kind = match get_string(object, "type", &diagnostics_path, ctx)?.as_deref() {
        Some("cache_hit") => CacheDiagnosticsKind::Hit,
        Some("comparison_response_not_found") => CacheDiagnosticsKind::ComparisonResponseNotFound,
        Some("unavailable") => CacheDiagnosticsKind::Unavailable,
        Some("cache_miss") => {
            let Some(reason) = get_string(object, "reason", &diagnostics_path, ctx)? else {
                ctx.losses.invalid(
                    &diagnostics_path,
                    "cache_miss diagnostics are missing the required `reason`",
                    None,
                );
                return Ok(None);
            };
            let reason = match reason.as_str() {
                "model_changed" => CacheMissReason::ModelChanged,
                "prompt_cache_key_changed" => CacheMissReason::PromptCacheKeyChanged,
                "tools_changed" => CacheMissReason::ToolsChanged,
                "text_format_changed" => CacheMissReason::TextFormatChanged,
                "reasoning_effort_changed" => CacheMissReason::ReasoningEffortChanged,
                "verbosity_changed" => CacheMissReason::VerbosityChanged,
                "context_compacted" => CacheMissReason::ContextCompacted,
                "input_changed" => CacheMissReason::InputChanged,
                "service_tier_changed" => CacheMissReason::ServiceTierChanged,
                other => {
                    ctx.losses.dropped(
                        join_path(&diagnostics_path, "reason"),
                        format!("unknown Responses cache miss reason `{other}`"),
                        object.get("reason"),
                    );
                    return Ok(None);
                }
            };
            CacheDiagnosticsKind::Miss {
                reason,
                cache_missed_tokens: get_u64(
                    object,
                    "cache_missed_tokens",
                    &diagnostics_path,
                    ctx,
                )?,
                comparison_reusable_tokens: get_u64(
                    object,
                    "comparison_reusable_tokens",
                    &diagnostics_path,
                    ctx,
                )?,
            }
        }
        Some(other) => {
            ctx.losses.dropped(
                &diagnostics_path,
                format!("unknown Responses prompt cache diagnostics type `{other}`"),
                Some(value),
            );
            return Ok(None);
        }
        None => return Ok(None),
    };
    ctx.unknown_fields(
        object,
        &[
            "type",
            "reason",
            "cache_missed_tokens",
            "comparison_reusable_tokens",
        ],
        &diagnostics_path,
    );
    Ok(Some(CacheDiagnostics {
        kind,
        source_path: diagnostics_path,
    }))
}

pub(crate) fn encode_usage(usage: &Usage, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let (input_details, output_details) = if ctx.from == crate::Format::OpenAiChatCompletions {
        ("prompt_tokens_details", "completion_tokens_details")
    } else {
        ("input_tokens_details", "output_tokens_details")
    };
    if let Some(tokens) = usage.audio_input_tokens {
        ctx.losses.dropped(
            join_path(path, &format!("{input_details}/audio_tokens")),
            "Responses usage has no audio input token counter",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.audio_output_tokens {
        ctx.losses.dropped(
            join_path(path, &format!("{output_details}/audio_tokens")),
            "Responses usage has no audio output token counter",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.accepted_prediction_tokens {
        ctx.losses.dropped(
            join_path(
                path,
                &format!("{output_details}/accepted_prediction_tokens"),
            ),
            "Responses usage has no prediction token counters",
            Some(&Value::Number(tokens.into())),
        );
    }
    if let Some(tokens) = usage.rejected_prediction_tokens {
        ctx.losses.dropped(
            join_path(
                path,
                &format!("{output_details}/rejected_prediction_tokens"),
            ),
            "Responses usage has no prediction token counters",
            Some(&Value::Number(tokens.into())),
        );
    }
    if usage.web_fetch_requests.is_some() {
        ctx.losses.dropped(
            join_path(path, "server_tool_use/web_fetch_requests"),
            "Responses `tool_usage` has no web-fetch counter",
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
    let output_tokens = match usage.output_tokens {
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
    let cache_read = match usage.cache_read_tokens {
        Some(tokens) => tokens,
        None => {
            ctx.losses.synthesized(
                join_path(path, "input_tokens_details/cached_tokens"),
                "cached input token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    let cache_write = match usage.cache_write_total() {
        Some(tokens) => tokens,
        None => {
            ctx.losses.synthesized(
                join_path(path, "input_tokens_details/cache_write_tokens"),
                "cache-write token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    let prompt_tokens = input_tokens
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    let derived_total = prompt_tokens.saturating_add(output_tokens);
    if let Some(total) = usage.total_tokens
        && total != derived_total
    {
        ctx.losses.approximated(
            join_path(path, "total_tokens"),
            "total_tokens was recomputed from input and output tokens",
            Some(&Value::Number(total.into())),
        );
    }

    let mut write_details = Map::new();
    let mut has_write_details = false;
    if let Some(tokens) = usage.cache_write_30m_tokens {
        write_details.insert("ttl_30m_tokens".into(), Value::Number(tokens.into()));
        has_write_details = true;
    }
    if let Some(tokens) = usage.cache_write_12h_tokens {
        write_details.insert("ttl_12h_tokens".into(), Value::Number(tokens.into()));
        has_write_details = true;
    }
    match (usage.cache_write_5m_tokens, usage.cache_write_1h_tokens) {
        (None, None) => {}
        (five, hour) => {
            let five = five.unwrap_or(0);
            let hour = hour.unwrap_or(0);
            if five > 0 {
                ctx.losses.approximated(
                    join_path(path, "cache_creation/ephemeral_5m_input_tokens"),
                    "Anthropic 5m cache write mapped to the Responses 30m retention bucket",
                    None,
                );
            }
            if hour > 0 {
                ctx.losses.approximated(
                    join_path(path, "cache_creation/ephemeral_1h_input_tokens"),
                    "Anthropic 1h cache write mapped to the Responses 12h retention bucket",
                    None,
                );
            }
            let current_30m = write_details
                .get("ttl_30m_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let current_12h = write_details
                .get("ttl_12h_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            write_details.insert(
                "ttl_30m_tokens".into(),
                Value::Number(current_30m.saturating_add(five).into()),
            );
            write_details.insert(
                "ttl_12h_tokens".into(),
                Value::Number(current_12h.saturating_add(hour).into()),
            );
            has_write_details = true;
        }
    }
    if !has_write_details && cache_write > 0 {
        ctx.losses.synthesized(
            join_path(path, "input_tokens_details/cache_write_tokens_details"),
            "cache-write retention breakdown was unavailable; all tokens were attributed to the 30m bucket",
            None,
        );
        write_details.insert("ttl_30m_tokens".into(), Value::Number(cache_write.into()));
        write_details.insert("ttl_12h_tokens".into(), Value::Number(0.into()));
        has_write_details = true;
    }
    if has_write_details {
        if !write_details.contains_key("ttl_30m_tokens") {
            write_details.insert("ttl_30m_tokens".into(), Value::Number(0.into()));
        }
        if !write_details.contains_key("ttl_12h_tokens") {
            write_details.insert("ttl_12h_tokens".into(), Value::Number(0.into()));
        }
    }

    let mut input_details = Map::new();
    input_details.insert("cached_tokens".into(), Value::Number(cache_read.into()));
    input_details.insert(
        "cache_write_tokens".into(),
        Value::Number(cache_write.into()),
    );
    if has_write_details {
        input_details.insert(
            "cache_write_tokens_details".into(),
            Value::Object(write_details),
        );
    }

    let mut output_details = Map::new();
    let reasoning_tokens = match usage.reasoning_tokens {
        Some(tokens) => tokens,
        None => {
            ctx.losses.synthesized(
                join_path(path, "output_tokens_details/reasoning_tokens"),
                "reasoning token usage was unavailable; 0 was emitted",
                None,
            );
            0
        }
    };
    output_details.insert(
        "reasoning_tokens".into(),
        Value::Number(reasoning_tokens.into()),
    );

    json!({
        "input_tokens": prompt_tokens,
        "input_tokens_details": input_details,
        "output_tokens": output_tokens,
        "output_tokens_details": output_details,
        "total_tokens": derived_total
    })
}

/// Build the response-level `tool_usage` object from the IR usage. It is emitted
/// only when the source reported billable web searches; the schema requires both
/// families, so image-generation counters are zero-filled.
pub(crate) fn encode_tool_usage(usage: &Usage) -> Option<Value> {
    let requests = usage.web_search_requests?;
    Some(json!({
        "image_gen": {
            "input_tokens": 0,
            "input_tokens_details": {"text_tokens": 0, "image_tokens": 0},
            "output_tokens": 0,
            "output_tokens_details": {"text_tokens": 0, "image_tokens": 0},
            "total_tokens": 0
        },
        "web_search": {"num_requests": requests}
    }))
}

/// Build the response-level `prompt_cache_diagnostics` object from the IR.
pub(crate) fn encode_cache_diagnostics(diagnostics: &CacheDiagnostics, ctx: &mut Ctx<'_>) -> Value {
    let path = &diagnostics.source_path;
    match &diagnostics.kind {
        CacheDiagnosticsKind::Hit => json!({"type": "cache_hit"}),
        CacheDiagnosticsKind::ComparisonResponseNotFound => {
            json!({"type": "comparison_response_not_found"})
        }
        CacheDiagnosticsKind::Pending => {
            ctx.losses.approximated(
                path,
                "Anthropic reports a pending cache comparison as `null`; Responses has no pending state, so `unavailable` was emitted",
                None,
            );
            json!({"type": "unavailable"})
        }
        CacheDiagnosticsKind::Unavailable => json!({"type": "unavailable"}),
        CacheDiagnosticsKind::Miss {
            reason,
            cache_missed_tokens,
            comparison_reusable_tokens,
        } => {
            let target = match reason {
                CacheMissReason::ModelChanged => "model_changed",
                CacheMissReason::PromptCacheKeyChanged => "prompt_cache_key_changed",
                CacheMissReason::ToolsChanged => "tools_changed",
                CacheMissReason::TextFormatChanged => "text_format_changed",
                CacheMissReason::ReasoningEffortChanged => "reasoning_effort_changed",
                CacheMissReason::VerbosityChanged => "verbosity_changed",
                CacheMissReason::ContextCompacted => "context_compacted",
                CacheMissReason::InputChanged => "input_changed",
                CacheMissReason::ServiceTierChanged => "service_tier_changed",
                CacheMissReason::MessagesChanged | CacheMissReason::SystemChanged => {
                    ctx.losses.approximated(
                        join_path(path, "cache_miss_reason"),
                        format!(
                            "Anthropic cache miss reason `{reason:?}` has no Responses equivalent; it was reported as `input_changed`"
                        ),
                        None,
                    );
                    "input_changed"
                }
            };
            let tokens = match cache_missed_tokens {
                Some(tokens) => *tokens,
                None => {
                    ctx.losses.synthesized(
                        join_path(path, "cache_missed_input_tokens"),
                        "the cache miss token count was unavailable; 0 was emitted",
                        None,
                    );
                    0
                }
            };
            let mut object = json!({
                "type": "cache_miss",
                "reason": target,
                "cache_missed_tokens": tokens
            });
            if let Some(reusable) = comparison_reusable_tokens {
                object["comparison_reusable_tokens"] = Value::Number((*reusable).into());
            }
            object
        }
    }
}

pub(crate) fn encode(response: &Response, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let created_at = match response.created_at {
        Some(created_at) => created_at,
        None => {
            ctx.losses.synthesized(
                "/created_at",
                "the source response has no creation timestamp; a value was synthesized",
                None,
            );
            ctx.options.timestamp_now()
        }
    };
    if response.system_fingerprint.is_some() {
        ctx.losses.dropped(
            "/system_fingerprint",
            "Responses have no system fingerprint",
            None,
        );
    }
    if response.audio.is_some() {
        ctx.losses.dropped(
            join_path(&response.source_message_path, "audio"),
            "Responses output messages have no audio object",
            None,
        );
    }
    let has_refusal = response
        .content
        .iter()
        .any(|block| matches!(block, Block::Refusal(_)));
    let has_tool_use = response
        .content
        .iter()
        .any(|block| matches!(block, Block::ToolUse(_)));
    let (status, incomplete_reason) = encode_status(
        &response.stop,
        &response.source_stop_path,
        has_refusal,
        has_tool_use,
        ctx,
    );
    if response.stop_sequence.is_some() {
        ctx.losses.dropped(
            "/stop_sequence",
            "Responses have no matched stop-sequence field",
            None,
        );
    }

    let output = encode_output_items(response, ctx);

    let usage = if response.usage.is_empty() && !response.usage_synthesized {
        None
    } else {
        Some(encode_usage(
            &response.usage,
            &response.source_usage_path,
            ctx,
        ))
    };
    let tier_path = crate::util::source_path(
        ctx.from,
        "usage/service_tier",
        "service_tier",
        "service_tier",
    );
    let service_tier = crate::convert::openai_response_service_tier(
        response.service_tier.or(response.usage.service_tier),
        response.usage.speed,
        crate::Format::OpenAiResponses,
        &tier_path,
        ctx,
    );

    report_synthesized_response_defaults(ctx);
    let mut object = response_object(
        &response.id,
        &response.model,
        created_at,
        status,
        incomplete_reason,
        output,
        usage,
        service_tier.as_deref(),
    );
    if let Some(tool_usage) = encode_tool_usage(&response.usage) {
        object["tool_usage"] = tool_usage;
    }
    if let Some(diagnostics) = &response.cache_diagnostics {
        object["prompt_cache_diagnostics"] = encode_cache_diagnostics(diagnostics, ctx);
    }
    if !response.metadata.is_empty() {
        let mut metadata = Map::new();
        for (key, value) in &response.metadata {
            metadata.insert(key.clone(), Value::String(value.clone()));
        }
        object["metadata"] = Value::Object(metadata);
    }
    if let Some(moderation) = &response.moderation {
        object["moderation"] =
            crate::convert::moderation::to_responses(moderation, "/moderation", ctx);
    }
    if status == "incomplete"
        && let Some(items) = object["output"].as_array_mut()
    {
        for item in items {
            if item.get("status").is_some_and(Value::is_string) {
                item["status"] = Value::String("incomplete".into());
            }
        }
    }
    Ok(object)
}

fn encode_output_items(response: &Response, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let mut output = Vec::new();
    let mut item_index = 0usize;
    let mut message_blocks = Vec::new();
    for (index, block) in response.content.iter().enumerate() {
        let fallback = join_path("/output", &index.to_string());
        let path = block.source_path_or(&fallback);
        match block {
            Block::Text(_) | Block::Refusal(_) => message_blocks.push(block),
            Block::Thinking(thinking) => {
                flush_output_message(&mut message_blocks, &mut item_index, &mut output, ctx);
                report_synthesized_output_item_id(ctx, item_index);
                output.push(items::encode_reasoning(
                    thinking,
                    synthesized_item_id("rs", item_index),
                    path,
                    ctx,
                ));
                item_index += 1;
            }
            Block::RedactedThinking(redacted) => {
                flush_output_message(&mut message_blocks, &mut item_index, &mut output, ctx);
                ctx.losses.approximated(
                    path,
                    "Anthropic redacted_thinking was represented as a Responses reasoning item; the block type cannot be distinguished from encrypted reasoning",
                    None,
                );
                report_synthesized_output_item_id(ctx, item_index);
                output.push(items::redacted_reasoning(
                    &synthesized_item_id("rs", item_index),
                    &redacted.data,
                    "completed",
                ));
                item_index += 1;
            }
            Block::ToolUse(tool) => {
                flush_output_message(&mut message_blocks, &mut item_index, &mut output, ctx);
                output.push(items::encode_tool_call(tool, None, path, ctx));
                item_index += 1;
            }
            Block::ToolResult(result) => {
                flush_output_message(&mut message_blocks, &mut item_index, &mut output, ctx);
                if result.is_error == Some(true) {
                    ctx.losses.dropped(
                        join_path(path, "is_error"),
                        "Responses tool outputs have no `is_error` field",
                        None,
                    );
                }
                if result.cache_control.is_some() {
                    ctx.losses.dropped(
                        join_path(path, "cache_control"),
                        "Responses tool outputs cannot carry a cache breakpoint",
                        None,
                    );
                }
                if result.toolset_name.is_some() {
                    ctx.losses.dropped(
                        join_path(path, "toolset_name"),
                        "Responses tool outputs have no toolset field",
                        None,
                    );
                }
                output.push(json!({
                    "type": "function_call_output",
                    "call_id": result.tool_use_id,
                    "output": encode_tool_output(
                        &result.content,
                        &join_path(path, "content"),
                        ctx
                    )
                }));
                item_index += 1;
            }
            Block::Opaque(opaque) => {
                ctx.losses.dropped(
                    path,
                    format!(
                        "Responses output has no representation for a `{}` block",
                        opaque.block_type
                    ),
                    Some(&opaque.value),
                );
            }
            Block::Image(_) | Block::Document(_) | Block::Audio(_) => {
                ctx.losses.dropped(
                    path,
                    "Responses output messages only support text and refusal content",
                    None,
                );
            }
        }
    }
    flush_output_message(&mut message_blocks, &mut item_index, &mut output, ctx);
    output
}

/// Map a target stop reason to the Responses status fields; shared by the
/// non-streaming encoder and the streaming transcoders.
pub(crate) fn encode_status(
    stop: &Option<StopReason>,
    stop_path: &str,
    has_refusal: bool,
    has_tool_use: bool,
    ctx: &mut Ctx<'_>,
) -> (&'static str, Option<&'static str>) {
    match stop {
        Some(StopReason::MaxTokens) => ("incomplete", Some("max_output_tokens")),
        Some(StopReason::ContentFilter) => ("incomplete", Some("content_filter")),
        Some(StopReason::ModelContextWindowExceeded) => {
            ctx.losses.approximated(
                stop_path,
                "Anthropic `model_context_window_exceeded` mapped to Responses `incomplete` with `max_output_tokens`",
                None,
            );
            ("incomplete", Some("max_output_tokens"))
        }
        Some(StopReason::Refusal) => {
            if !has_refusal {
                ctx.losses.approximated(
                    stop_path,
                    "refusal stop reason without refusal content has no Responses status; `completed` was emitted",
                    None,
                );
            }
            ("completed", None)
        }
        Some(StopReason::ToolUse) if !has_tool_use => {
            ctx.losses.approximated(
                stop_path,
                "tool_use stop reason without a tool call in the output; Responses status `completed` cannot represent it",
                None,
            );
            ("completed", None)
        }
        Some(StopReason::EndTurn) if has_tool_use => {
            ctx.losses.approximated(
                stop_path,
                "end_turn stop reason with tool calls in the output; Responses status `completed` decodes back as tool_use",
                None,
            );
            ("completed", None)
        }
        Some(stop) => {
            if !matches!(stop, StopReason::EndTurn | StopReason::ToolUse) {
                ctx.losses.approximated(
                    stop_path,
                    "source stop reason has no Responses status; `completed` was emitted",
                    None,
                );
            }
            ("completed", None)
        }
        None => {
            ctx.losses.synthesized(
                stop_path,
                "source response has no stop reason; `completed` was synthesized",
                None,
            );
            ("completed", None)
        }
    }
}

/// Report the required Responses response fields that have no IR source and
/// are emitted with neutral defaults.
pub(crate) fn report_synthesized_response_defaults(ctx: &mut Ctx<'_>) {
    ctx.losses.synthesized(
        "/parallel_tool_calls",
        "Responses requires `parallel_tool_calls`; the neutral default `true` was synthesized",
        None,
    );
    ctx.losses.synthesized(
        "/tool_choice",
        "Responses requires `tool_choice`; the neutral default `auto` was synthesized",
        None,
    );
    ctx.losses.synthesized(
        "/tools",
        "Responses requires `tools`; an empty array was synthesized",
        None,
    );
}

/// Build a complete Responses `response` object; shared with the streaming
/// transcoder.
#[allow(clippy::too_many_arguments)]
pub(crate) fn response_object(
    id: &str,
    model: &str,
    created_at: i64,
    status: &str,
    incomplete_reason: Option<&str>,
    output: Vec<Value>,
    usage: Option<Value>,
    service_tier: Option<&str>,
) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String(id.to_owned()));
    map.insert("object".into(), Value::String("response".into()));
    map.insert("created_at".into(), Value::Number(created_at.into()));
    map.insert("status".into(), Value::String(status.into()));
    map.insert("error".into(), Value::Null);
    map.insert(
        "incomplete_details".into(),
        incomplete_reason
            .map(|reason| json!({"reason": reason}))
            .unwrap_or(Value::Null),
    );
    map.insert("instructions".into(), Value::Null);
    map.insert("max_output_tokens".into(), Value::Null);
    map.insert("model".into(), Value::String(model.to_owned()));
    map.insert("output".into(), Value::Array(output));
    map.insert("parallel_tool_calls".into(), Value::Bool(true));
    map.insert("metadata".into(), Value::Object(Map::new()));
    map.insert("tool_choice".into(), Value::String("auto".into()));
    map.insert("tools".into(), Value::Array(Vec::new()));
    map.insert("temperature".into(), Value::Null);
    map.insert("top_p".into(), Value::Null);
    map.insert("usage".into(), usage.unwrap_or(Value::Null));
    map.insert("access_programs".into(), Value::Null);
    if let Some(tier) = service_tier {
        map.insert("service_tier".into(), Value::String(tier.to_owned()));
    }
    Value::Object(map)
}

fn flush_output_message(
    blocks: &mut Vec<&Block>,
    item_index: &mut usize,
    output: &mut Vec<Value>,
    ctx: &mut Ctx<'_>,
) {
    if blocks.is_empty() {
        return;
    }
    let owned: Vec<Block> = blocks.iter().map(|block| (*block).clone()).collect();
    let content = encode_output_content_parts(&owned, "/output", ctx);
    report_synthesized_output_item_id(ctx, *item_index);
    output.push(json!({
        "type": "message",
        "id": synthesized_item_id("msg", *item_index),
        "role": "assistant",
        "status": "completed",
        "content": content
    }));
    *item_index += 1;
    blocks.clear();
}

fn synthesized_item_id(kind: &str, item_index: usize) -> String {
    format!("{kind}_{item_index}")
}

fn report_synthesized_output_item_id(ctx: &mut Ctx<'_>, item_index: usize) {
    ctx.losses.synthesized(
        format!("/output/{item_index}/id"),
        "Responses output item id was synthesized",
        None,
    );
}
