use serde_json::Value;

use crate::{
    ConversionOptions, Error, Loss,
    ir::{self, Effort, ServiceTier, StopReason},
    sse::SseEvent,
    util::Ctx,
};

pub(crate) mod annotations;
pub(crate) mod anthropic_messages;
pub(crate) mod capabilities;
pub(crate) mod logprobs;
pub(crate) mod moderation;
pub(crate) mod openai_chat;
pub(crate) mod openai_responses;

/// Stateful transcoder for one SSE stream direction.
pub(crate) trait SseTranscoder: Send {
    fn push(&mut self, event: &SseEvent, options: &ConversionOptions) -> Result<String, Error>;
    fn finish(&mut self, options: &ConversionOptions) -> Result<String, Error>;
    fn losses(&self) -> &[Loss];
    fn take_losses(&mut self) -> Vec<Loss>;
}

pub(crate) fn decode_request(
    format: crate::Format,
    value: &Value,
    ctx: &mut Ctx<'_>,
) -> Result<ir::Request, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::request::decode(value, ctx),
        crate::Format::OpenAiResponses => openai_responses::request::decode(value, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::request::decode(value, ctx),
    }
}

pub(crate) fn encode_request(
    format: crate::Format,
    request: &ir::Request,
    ctx: &mut Ctx<'_>,
) -> Result<Value, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::request::encode(request, ctx),
        crate::Format::OpenAiResponses => openai_responses::request::encode(request, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::request::encode(request, ctx),
    }
}

pub(crate) fn decode_response(
    format: crate::Format,
    value: &Value,
    ctx: &mut Ctx<'_>,
) -> Result<ir::Response, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::response::decode(value, ctx),
        crate::Format::OpenAiResponses => openai_responses::response::decode(value, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::response::decode(value, ctx),
    }
}

pub(crate) fn encode_response(
    format: crate::Format,
    response: &ir::Response,
    ctx: &mut Ctx<'_>,
) -> Result<Value, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::response::encode(response, ctx),
        crate::Format::OpenAiResponses => openai_responses::response::encode(response, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::response::encode(response, ctx),
    }
}

pub(crate) fn is_error_body(format: crate::Format, value: &Value) -> bool {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::error::is_error(value),
        crate::Format::OpenAiResponses => openai_responses::error::is_error(value),
        crate::Format::AnthropicMessages => anthropic_messages::error::is_error(value),
    }
}

pub(crate) fn decode_error(
    format: crate::Format,
    value: &Value,
    ctx: &mut Ctx<'_>,
) -> Result<ir::ErrorBody, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::error::decode(value, ctx),
        crate::Format::OpenAiResponses => openai_responses::error::decode(value, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::error::decode(value, ctx),
    }
}

pub(crate) fn encode_error(
    format: crate::Format,
    error: &ir::ErrorBody,
    ctx: &mut Ctx<'_>,
) -> Result<Value, Error> {
    match format {
        crate::Format::OpenAiChatCompletions => openai_chat::error::encode(error, ctx),
        crate::Format::OpenAiResponses => openai_responses::error::encode(error, ctx),
        crate::Format::AnthropicMessages => anthropic_messages::error::encode(error, ctx),
    }
}

pub(crate) fn new_stream_transcoder(
    from: crate::Format,
    to: crate::Format,
) -> Box<dyn SseTranscoder> {
    match (from, to) {
        (crate::Format::OpenAiChatCompletions, crate::Format::AnthropicMessages) => {
            Box::new(openai_chat::stream::OpenAiToAnthropic::new())
        }
        (crate::Format::AnthropicMessages, crate::Format::OpenAiChatCompletions) => {
            Box::new(anthropic_messages::stream::AnthropicToOpenAi::new())
        }
        (crate::Format::OpenAiResponses, crate::Format::OpenAiChatCompletions) => {
            Box::new(openai_responses::stream::ResponsesToOpenAi::new())
        }
        (crate::Format::OpenAiResponses, crate::Format::AnthropicMessages) => {
            Box::new(openai_responses::stream::ResponsesToAnthropic::new())
        }
        (crate::Format::OpenAiChatCompletions, crate::Format::OpenAiResponses) => {
            Box::new(openai_responses::stream::OpenAiToResponses::new())
        }
        (crate::Format::AnthropicMessages, crate::Format::OpenAiResponses) => {
            Box::new(openai_responses::stream::AnthropicToResponses::new())
        }
        _ => unreachable!("identity and same-format conversions are handled by the facade"),
    }
}

/// Target protocols derive tool execution from the stop reason. When the source
/// stop reason contradicts the tool content, reconcile it to the value an agent
/// loop must observe and report the adjustment.
pub(crate) fn reconcile_stop_with_tools(
    stop: &StopReason,
    has_tool_use: bool,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> StopReason {
    match stop {
        StopReason::EndTurn if has_tool_use => {
            ctx.losses.approximated(
                path,
                "the source stop reason says the turn ended naturally, but the response contains tool calls; the target stop reason was changed to `tool_use`",
                None,
            );
            StopReason::ToolUse
        }
        StopReason::ToolUse if !has_tool_use => {
            ctx.losses.approximated(
                path,
                "the source stop reason says a tool was used, but the response contains no tool call; the target stop reason was changed to a natural end",
                None,
            );
            StopReason::EndTurn
        }
        other => other.clone(),
    }
}

pub(crate) fn stop_to_openai(stop: &StopReason, path: &str, ctx: &mut Ctx<'_>) -> &'static str {
    match stop {
        StopReason::EndTurn => "stop",
        StopReason::StopSequence => {
            ctx.losses.approximated(
                path,
                "Anthropic `stop_sequence` mapped to OpenAI `stop`; the matched sequence is not representable",
                None,
            );
            "stop"
        }
        StopReason::MaxTokens => "length",
        StopReason::ToolUse => "tool_calls",
        StopReason::PauseTurn => {
            ctx.losses.approximated(
                path,
                "Anthropic `pause_turn` has no OpenAI equivalent; mapped to `stop`",
                None,
            );
            "stop"
        }
        StopReason::ModelContextWindowExceeded => {
            ctx.losses.approximated(
                path,
                "Anthropic `model_context_window_exceeded` has no OpenAI equivalent; mapped to `length`",
                None,
            );
            "length"
        }
        StopReason::Refusal => {
            ctx.losses.approximated(
                path,
                "Anthropic `refusal` mapped to OpenAI `content_filter`",
                None,
            );
            "content_filter"
        }
        StopReason::ContentFilter => "content_filter",
        StopReason::InterruptedSystemResource => {
            ctx.losses.approximated(
                path,
                "DeepSeek `insufficient_system_resource` has no OpenAI equivalent; mapped to `stop`",
                None,
            );
            "stop"
        }
        StopReason::Aborted => {
            ctx.losses.approximated(
                path,
                "DeepSeek `aborted` has no OpenAI equivalent; mapped to `stop`",
                None,
            );
            "stop"
        }
        StopReason::Unknown(value) => {
            ctx.losses.approximated(
                path,
                format!("unknown stop reason `{value}` mapped to `stop`"),
                None,
            );
            "stop"
        }
    }
}

pub(crate) fn stop_to_anthropic(stop: &StopReason, path: &str, ctx: &mut Ctx<'_>) -> String {
    match stop {
        StopReason::EndTurn => "end_turn".into(),
        StopReason::MaxTokens => "max_tokens".into(),
        StopReason::StopSequence => "stop_sequence".into(),
        StopReason::ToolUse => "tool_use".into(),
        StopReason::PauseTurn => "pause_turn".into(),
        StopReason::Refusal => "refusal".into(),
        StopReason::ModelContextWindowExceeded => "model_context_window_exceeded".into(),
        StopReason::ContentFilter => {
            ctx.losses.approximated(
                path,
                "OpenAI `content_filter` mapped to Anthropic `refusal`",
                None,
            );
            "refusal".into()
        }
        StopReason::InterruptedSystemResource => {
            ctx.losses.approximated(
                path,
                "DeepSeek `insufficient_system_resource` mapped to Anthropic `pause_turn`",
                None,
            );
            "pause_turn".into()
        }
        StopReason::Aborted => {
            ctx.losses.approximated(
                path,
                "DeepSeek `aborted` mapped to Anthropic `pause_turn`",
                None,
            );
            "pause_turn".into()
        }
        StopReason::Unknown(value) => {
            ctx.losses.approximated(
                path,
                format!("unknown finish reason `{value}` mapped to `end_turn`"),
                None,
            );
            "end_turn".into()
        }
    }
}

pub(crate) fn effort_to_str(effort: Effort) -> &'static str {
    match effort {
        Effort::Minimal => "minimal",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::Xhigh => "xhigh",
        Effort::Max => "max",
    }
}

pub(crate) fn effort_to_anthropic(effort: Effort, path: &str, ctx: &mut Ctx<'_>) -> &'static str {
    match effort {
        Effort::Minimal => {
            ctx.losses.approximated(
                path,
                "OpenAI `minimal` reasoning effort has no Anthropic equivalent; mapped to `low`",
                None,
            );
            "low"
        }
        other => effort_to_str(other),
    }
}

fn service_tier_to_openai(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
    batch_loss: &str,
) -> &'static str {
    match tier {
        ServiceTier::Auto => "auto",
        ServiceTier::Default => "default",
        ServiceTier::Flex => "flex",
        ServiceTier::Scale => "scale",
        ServiceTier::Priority => "priority",
        ServiceTier::Fast => "fast",
        ServiceTier::Ultrafast => "ultrafast",
        ServiceTier::Standard => "default",
        ServiceTier::Batch => {
            ctx.losses.approximated(path, batch_loss, None);
            "flex"
        }
        ServiceTier::StandardOnly => {
            ctx.losses.approximated(
                path,
                "Anthropic `standard_only` mapped to OpenAI `default`",
                None,
            );
            "default"
        }
    }
}

pub(crate) fn service_tier_to_openai_request(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    match tier {
        // `standard_only` and `default` both mean the standard pricing and
        // performance tier; the conversion is exact.
        ServiceTier::StandardOnly => "default",
        _ => service_tier_to_openai(
            tier,
            path,
            ctx,
            "Anthropic batch service tier mapped to OpenAI `flex`",
        ),
    }
}

pub(crate) fn service_tier_to_chat(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    match tier {
        ServiceTier::Ultrafast => {
            ctx.losses.approximated(
                path,
                "OpenAI Responses `ultrafast` service tier has no Chat Completions equivalent; mapped to `fast`",
                None,
            );
            "fast"
        }
        _ => service_tier_to_openai_request(tier, path, ctx),
    }
}

pub(crate) fn service_tier_to_anthropic_request(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    match tier {
        ServiceTier::Auto => "auto",
        ServiceTier::StandardOnly => "standard_only",
        ServiceTier::Default => "standard_only",
        ServiceTier::Priority => "auto",
        ServiceTier::Fast => "auto",
        ServiceTier::Ultrafast => {
            ctx.losses.approximated(
                path,
                "OpenAI ultrafast tier has no Anthropic request equivalent; mapped to `auto`",
                None,
            );
            "auto"
        }
        ServiceTier::Flex | ServiceTier::Scale => {
            ctx.losses.approximated(
                path,
                "OpenAI flex/scale tier mapped to Anthropic `standard_only`",
                None,
            );
            "standard_only"
        }
        ServiceTier::Standard | ServiceTier::Batch => {
            ctx.losses.approximated(
                path,
                "service tier is not a valid Anthropic request tier",
                None,
            );
            "standard_only"
        }
    }
}

pub(crate) fn service_tier_to_openai_response(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    service_tier_to_openai(
        tier,
        path,
        ctx,
        "Anthropic batch tier mapped to OpenAI `flex`",
    )
}

/// Compute the OpenAI response `service_tier` from the IR's tier and speed.
///
/// Anthropic `speed: fast` is OpenAI fast mode (responses report `priority`);
/// an explicit `speed: standard` with no tier means the standard `default`
/// tier. `tier_path` is the source JSON pointer used for loss reporting.
pub(crate) fn openai_response_service_tier(
    service_tier: Option<ServiceTier>,
    speed: Option<crate::ir::Speed>,
    target: crate::Format,
    tier_path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<String> {
    if speed == Some(crate::ir::Speed::Fast) {
        ctx.losses.approximated(
            "/usage/speed",
            "Anthropic usage `speed: fast` has no exact OpenAI equivalent; `service_tier: priority` was emitted",
            None,
        );
        if service_tier.is_some() {
            ctx.losses.approximated(
                tier_path,
                "Anthropic usage `speed: fast` takes precedence over the reported service tier; OpenAI reports `priority`",
                None,
            );
        }
        return Some("priority".into());
    }
    if speed == Some(crate::ir::Speed::Standard) && service_tier.is_none() {
        return Some("default".into());
    }
    service_tier.map(|tier| match target {
        crate::Format::OpenAiChatCompletions => {
            service_tier_to_chat(tier, tier_path, ctx).to_owned()
        }
        _ => service_tier_to_openai_response(tier, tier_path, ctx).to_owned(),
    })
}

pub(crate) fn service_tier_to_anthropic_response(
    tier: ServiceTier,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    match tier {
        ServiceTier::Standard | ServiceTier::Default => "standard",
        ServiceTier::Priority => "priority",
        ServiceTier::Fast => {
            ctx.losses.approximated(
                path,
                "OpenAI fast mode mapped to the Anthropic priority service tier",
                None,
            );
            "priority"
        }
        ServiceTier::Ultrafast => {
            ctx.losses.approximated(
                path,
                "OpenAI ultrafast tier mapped to the Anthropic priority service tier",
                None,
            );
            "priority"
        }
        ServiceTier::Batch => "batch",
        ServiceTier::Auto => {
            ctx.losses.approximated(
                path,
                "OpenAI `auto` is not an Anthropic response tier; mapped to `standard`",
                None,
            );
            "standard"
        }
        ServiceTier::Flex | ServiceTier::Scale => {
            ctx.losses.approximated(
                path,
                "OpenAI flex/scale tier mapped to Anthropic `standard`",
                None,
            );
            "standard"
        }
        ServiceTier::StandardOnly => "standard",
    }
}

pub(crate) fn cache_control_to_anthropic(
    cache: &ir::CacheControl,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    let path = cache.source_path.as_deref().unwrap_or(path);
    let mut map = serde_json::Map::new();
    map.insert("type".into(), Value::String("ephemeral".into()));
    if let Some(ttl) = cache.ttl {
        let value = match ttl {
            ir::CacheTtl::FiveMinutes => "5m",
            ir::CacheTtl::OneHour => "1h",
            ir::CacheTtl::ThirtyMinutes => {
                ctx.losses.approximated(
                    path,
                    "OpenAI 30m cache TTL mapped to Anthropic 1h (longer retention)",
                    None,
                );
                "1h"
            }
            ir::CacheTtl::TwelveHours => {
                ctx.losses.approximated(
                    path,
                    "OpenAI 12h cache TTL mapped to Anthropic 1h (shorter retention)",
                    None,
                );
                "1h"
            }
        };
        map.insert("ttl".into(), Value::String(value.into()));
    } else if ctx.from != crate::Format::AnthropicMessages {
        ctx.losses.approximated(
            path,
            "OpenAI cache breakpoint has no explicit TTL; Anthropic defaults to 5m",
            None,
        );
    }
    Value::Object(map)
}

pub(crate) fn cache_control_to_openai(
    cache: &ir::CacheControl,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    let path = cache.source_path.as_deref().unwrap_or(path);
    let mut map = serde_json::Map::new();
    map.insert("mode".into(), Value::String("explicit".into()));
    if let Some(ttl) = cache.ttl {
        let value = match ttl {
            ir::CacheTtl::ThirtyMinutes => "30m",
            ir::CacheTtl::TwelveHours => "12h",
            ir::CacheTtl::FiveMinutes => {
                ctx.losses.approximated(
                    path,
                    "Anthropic 5m cache TTL mapped to OpenAI 30m (longer retention)",
                    None,
                );
                "30m"
            }
            ir::CacheTtl::OneHour => {
                ctx.losses.approximated(
                    path,
                    "Anthropic 1h cache TTL mapped to OpenAI 12h (longer retention)",
                    None,
                );
                "12h"
            }
        };
        map.insert("ttl".into(), Value::String(value.into()));
    } else if ctx.from == crate::Format::AnthropicMessages {
        ctx.losses.approximated(
            path,
            "Anthropic cache breakpoint has no explicit TTL (defaults to 5m); OpenAI inherits the request TTL",
            None,
        );
    }
    Value::Object(map)
}

/// Apply the request-level OpenAI prompt-cache TTL to breakpoints without
/// their own TTL, so the target never emits a mixed-TTL request.
pub(crate) fn apply_openai_cache_ttl(request: &mut ir::Request) {
    let Some(ttl) = request
        .prompt_cache_options
        .as_ref()
        .and_then(|options| options.ttl)
    else {
        return;
    };
    for text in &mut request.system {
        if let Some(cache) = &mut text.cache_control
            && cache.ttl.is_none()
        {
            cache.ttl = Some(ttl);
        }
    }
    for message in &mut request.messages {
        for block in &mut message.content {
            if let Some(cache) = block_cache_control_mut(block)
                && cache.ttl.is_none()
            {
                cache.ttl = Some(ttl);
            }
        }
    }
}

fn block_cache_control_mut(block: &mut ir::Block) -> Option<&mut ir::CacheControl> {
    match block {
        ir::Block::Text(text) => text.cache_control.as_mut(),
        ir::Block::Image(image) => image.cache_control.as_mut(),
        ir::Block::Document(document) => document.cache_control.as_mut(),
        ir::Block::ToolUse(tool) => tool.cache_control.as_mut(),
        ir::Block::ToolResult(result) => result.cache_control.as_mut(),
        _ => None,
    }
}

/// Drop tool results that do not answer a tool call from the immediately
/// preceding assistant turn; Chat and Responses require the pairing and would
/// otherwise reject an orphan continuation.
pub(crate) fn drop_orphan_tool_results(messages: &mut Vec<ir::Message>, ctx: &mut Ctx<'_>) {
    let mut pending = std::collections::HashSet::new();
    messages.retain_mut(|message| match message.role {
        ir::Role::Assistant => {
            for block in &message.content {
                if let ir::Block::ToolUse(tool) = block {
                    pending.insert(tool.id.clone());
                }
            }
            true
        }
        ir::Role::User => {
            let mut dropped_any = false;
            message.content.retain(|block| match block {
                ir::Block::ToolResult(result) => {
                    if pending.remove(&result.tool_use_id) {
                        true
                    } else {
                        ctx.losses.dropped(
                            &result.source_path,
                            format!(
                                "tool_result `{}` does not answer a tool call in the immediately preceding assistant message; the tool_result was dropped",
                                result.tool_use_id
                            ),
                            Some(&Value::String(result.tool_use_id.clone())),
                        );
                        dropped_any = true;
                        false
                    }
                }
                _ => true,
            });
            if message.content.is_empty() && dropped_any {
                ctx.losses.dropped(
                    message.source_path_or("/messages"),
                    "the user message contained only orphan tool results; the empty message was dropped",
                    None,
                );
                false
            } else {
                true
            }
        }
        _ => true,
    });
}

const RESERVED_REASONING_FIELDS: &[&str] = &[
    "",
    "role",
    "content",
    "refusal",
    "tool_calls",
    "function_call",
    "audio",
    "name",
    "tool_call_id",
    "annotations",
];

pub(crate) fn thinking_field(options: &ConversionOptions) -> Option<&str> {
    match &options.thinking {
        crate::ThinkingField::ReasoningContent => Some("reasoning_content"),
        crate::ThinkingField::Reasoning => Some("reasoning"),
        crate::ThinkingField::Custom(name)
            if !RESERVED_REASONING_FIELDS.contains(&name.as_str()) =>
        {
            Some(name.as_str())
        }
        crate::ThinkingField::Custom(_) | crate::ThinkingField::Drop => None,
    }
}

/// Decode a shared `allowed_callers` tool field (`direct` / `programmatic`).
pub(crate) fn decode_allowed_callers(
    map: &serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Vec<String>>, crate::Error> {
    let Some(value) = map.get("allowed_callers").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let field_path = crate::util::join_path(path, "allowed_callers");
    let Some(items) = value.as_array() else {
        ctx.losses.invalid(
            &field_path,
            "`allowed_callers` must be an array of strings",
            Some(value),
        );
        return Ok(None);
    };
    let mut callers = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(caller) => callers.push(caller.to_owned()),
            None => ctx.losses.invalid(
                crate::util::join_path(&field_path, &index.to_string()),
                "`allowed_callers` entries must be strings",
                Some(item),
            ),
        }
    }
    Ok(Some(callers))
}

/// Whether a schema can become an OpenAI strict-mode root schema: an object
/// root without `anyOf`/`oneOf`/`$ref`.
pub(crate) fn openai_strict_root_compatible(schema: &serde_json::Value) -> bool {
    let serde_json::Value::Object(map) = schema else {
        return false;
    };
    (map.get("type").and_then(serde_json::Value::as_str) == Some("object")
        || map.contains_key("properties")
        || map.contains_key("allOf"))
        && !map.contains_key("anyOf")
        && !map.contains_key("oneOf")
        && !map.contains_key("$ref")
}

/// Rewrite a schema for OpenAI strict mode: close every object, require every
/// property (optional ones become nullable unions) and drop unsupported
/// keywords, reporting each semantic approximation.
pub(crate) fn openai_strict_schema(
    schema: &serde_json::Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> serde_json::Value {
    let serde_json::Value::Object(map) = schema else {
        return schema.clone();
    };
    let mut out = map.clone();
    let merged_branches = merge_all_of_schema(&mut out, path, ctx);
    strip_strict_unsupported_keywords(&mut out, path, ctx);
    recurse_schema_children(&mut out, path, ctx);
    infer_schema_type(&mut out, path, ctx);
    enforce_object_strictness(&mut out, map, &merged_branches, path, ctx);
    serde_json::Value::Object(out)
}

fn merge_all_of_schema(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Vec<serde_json::Value> {
    let mut merged_branches = Vec::new();
    if let Some(serde_json::Value::Array(branches)) = out.remove("allOf") {
        ctx.losses.approximated(
            crate::util::join_path(path, "allOf"),
            "OpenAI strict mode does not support `allOf`; its branches were merged into the schema",
            Some(&serde_json::Value::Array(branches.clone())),
        );
        merged_branches = branches.clone();
        for (index, raw_branch) in branches.iter().enumerate() {
            let branch_path =
                crate::util::join_path(&crate::util::join_path(path, "allOf"), &index.to_string());
            let branch = openai_strict_schema(raw_branch, &branch_path, ctx);
            if let serde_json::Value::Object(branch) = branch {
                merge_schema_object(
                    out,
                    &branch,
                    path,
                    &branch_path,
                    raw_branch,
                    &branch_path,
                    ctx,
                );
            }
        }
    }
    merged_branches
}

fn strip_strict_unsupported_keywords(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    // OpenAI strict mode rejects these JSON Schema keywords outright.
    for key in [
        "not",
        "if",
        "then",
        "else",
        "dependentRequired",
        "dependentSchemas",
        "patternProperties",
    ] {
        if let Some(value) = out.remove(key) {
            ctx.losses.approximated(
                crate::util::join_path(path, key),
                format!("OpenAI strict mode does not support `{key}`; the keyword was dropped"),
                Some(&value),
            );
        }
    }
    let format = out
        .get("format")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if let Some(format) = format {
        const SUPPORTED_FORMATS: &[&str] = &[
            "date-time",
            "time",
            "date",
            "duration",
            "email",
            "hostname",
            "ipv4",
            "ipv6",
            "uuid",
        ];
        if !SUPPORTED_FORMATS.contains(&format.as_str()) {
            let value = out.remove("format").unwrap_or(serde_json::Value::Null);
            ctx.losses.approximated(
                crate::util::join_path(path, "format"),
                format!(
                    "OpenAI strict mode does not support string format `{format}`; the constraint was dropped"
                ),
                Some(&value),
            );
        }
    }
}

fn recurse_schema_children(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    for key in ["properties", "$defs", "definitions"] {
        if let Some(serde_json::Value::Object(entries)) = out.get_mut(key) {
            for (name, value) in entries.iter_mut() {
                *value = openai_strict_schema(
                    value,
                    &crate::util::join_key(&crate::util::join_path(path, key), name),
                    ctx,
                );
            }
        }
    }
    for key in ["items", "additionalProperties", "contains", "propertyNames"] {
        if let Some(value) = out.get_mut(key)
            && (value.is_object() || value.is_array())
        {
            *value = openai_strict_schema(value, &crate::util::join_path(path, key), ctx);
        }
    }
    for key in ["anyOf", "oneOf", "prefixItems"] {
        if let Some(serde_json::Value::Array(items)) = out.get_mut(key) {
            for (index, value) in items.iter_mut().enumerate() {
                *value = openai_strict_schema(
                    value,
                    &crate::util::join_path(&crate::util::join_path(path, key), &index.to_string()),
                    ctx,
                );
            }
        }
    }
}

fn infer_schema_type(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    if out.get("type").is_some()
        || out.contains_key("anyOf")
        || out.contains_key("oneOf")
        || out.contains_key("$ref")
    {
        return;
    }
    let inferred = if out.contains_key("properties") {
        Some("object")
    } else if out.contains_key("items") {
        Some("array")
    } else if let Some(value) = out.get("const") {
        json_value_type(value)
    } else if let Some(values) = out.get("enum").and_then(serde_json::Value::as_array) {
        let mut kinds = values.iter().filter_map(json_value_type);
        let first = kinds.next();
        if first.is_some() && kinds.all(|kind| Some(kind) == first) {
            first
        } else {
            None
        }
    } else {
        None
    };
    match inferred {
        Some(kind) => {
            out.insert("type".into(), serde_json::Value::String(kind.into()));
        }
        None => {
            // A mixed-type enum cannot take a single `type`. OpenAI strict
            // mode supports `anyOf`, so split the values by JSON type
            // instead of emitting an unsatisfiable object schema.
            if let Some(values) = out.remove("enum").and_then(|value| match value {
                serde_json::Value::Array(values) if !values.is_empty() => Some(values),
                _ => None,
            }) {
                let original = serde_json::Value::Array(values.clone());
                let mut groups: Vec<(&'static str, Vec<serde_json::Value>)> = Vec::new();
                for value in values {
                    let kind = json_value_type(&value).unwrap_or("object");
                    if let Some(group) = groups.iter_mut().find(|(name, _)| *name == kind) {
                        group.1.push(value);
                    } else {
                        groups.push((kind, vec![value]));
                    }
                }
                let branches = groups
                    .into_iter()
                    .map(|(kind, values)| {
                        if kind == "null" {
                            serde_json::json!({"type": "null"})
                        } else {
                            serde_json::json!({"type": kind, "enum": values})
                        }
                    })
                    .collect();
                out.insert("anyOf".into(), serde_json::Value::Array(branches));
                ctx.losses.approximated(
                    crate::util::join_path(path, "enum"),
                    "mixed-type `enum` was expanded into an `anyOf` union for OpenAI strict mode",
                    Some(&original),
                );
            } else {
                ctx.losses.approximated(
                    path,
                    "OpenAI strict mode requires a schema type; an empty object schema was substituted",
                    None,
                );
                out.insert("type".into(), serde_json::Value::String("object".into()));
            }
        }
    }
}

fn enforce_object_strictness(
    out: &mut serde_json::Map<String, serde_json::Value>,
    map: &serde_json::Map<String, serde_json::Value>,
    merged_branches: &[serde_json::Value],
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    let is_object = out.get("type").and_then(serde_json::Value::as_str) == Some("object")
        || out.contains_key("properties");
    if !is_object {
        return;
    }
    let original_required: Vec<String> = out
        .get("required")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let property_names: Vec<String> = out
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default();
    if !property_names.is_empty() {
        if let Some(serde_json::Value::Object(properties)) = out.get_mut("properties") {
            for name in &property_names {
                if original_required.iter().any(|required| required == name) {
                    continue;
                }
                let property_path =
                    crate::util::join_key(&crate::util::join_path(path, "properties"), name);
                if let Some(value) = properties.get_mut(name)
                    && !is_nullable(value)
                {
                    let original = value.clone();
                    *value = serde_json::json!({
                        "anyOf": [original, {"type": "null"}]
                    });
                    if map
                        .get("properties")
                        .and_then(serde_json::Value::as_object)
                        .is_some_and(|properties| properties.contains_key(name))
                    {
                        ctx.losses.approximated(
                            property_path,
                            "optional property converted to a nullable union for OpenAI strict mode",
                            None,
                        );
                    } else if let Some(source_path) =
                        find_branch_schema_property(merged_branches, path, name)
                    {
                        ctx.losses.approximated(
                            source_path,
                            "optional property converted to a nullable union for OpenAI strict mode",
                            None,
                        );
                    } else {
                        ctx.losses.synthesized(
                            property_path,
                            "merged optional property converted to a nullable union for OpenAI strict mode",
                            None,
                        );
                    }
                }
            }
        }
        let new_required: Vec<serde_json::Value> = property_names
            .iter()
            .map(|name| serde_json::Value::String(name.clone()))
            .collect();
        out.insert("required".into(), serde_json::Value::Array(new_required));
    }
    match out.get("additionalProperties") {
        Some(serde_json::Value::Bool(false)) => {}
        Some(value) => {
            let value = value.clone();
            let value_path = if map.contains_key("additionalProperties") {
                crate::util::join_path(path, "additionalProperties")
            } else {
                find_branch_schema_key(merged_branches, path, "additionalProperties")
                    .unwrap_or_else(|| path.to_owned())
            };
            ctx.losses.approximated(
                value_path,
                "OpenAI strict mode requires additionalProperties:false; the open object was closed",
                Some(&value),
            );
            out.insert(
                "additionalProperties".into(),
                serde_json::Value::Bool(false),
            );
        }
        None => {
            ctx.losses.synthesized(
                path,
                "OpenAI strict mode requires additionalProperties:false; it was added",
                None,
            );
            out.insert(
                "additionalProperties".into(),
                serde_json::Value::Bool(false),
            );
        }
    }
}

/// Find the source location of a top-level schema keyword inside a raw `allOf`
/// branch, descending into nested `allOf` arrays when the branch itself does not
/// carry the keyword. Losses for merged keywords must resolve in the source.
fn find_schema_key(raw: &serde_json::Value, base: &str, key: &str) -> Option<String> {
    if raw.get(key).is_some() {
        return Some(crate::util::join_path(base, key));
    }
    let branches = raw.get("allOf").and_then(serde_json::Value::as_array)?;
    for (index, branch) in branches.iter().enumerate() {
        let path =
            crate::util::join_path(&crate::util::join_path(base, "allOf"), &index.to_string());
        if let Some(found) = find_schema_key(branch, &path, key) {
            return Some(found);
        }
    }
    None
}

/// Find the source location of a named property inside a raw `allOf` branch,
/// descending into nested `allOf` arrays.
fn find_schema_property(raw: &serde_json::Value, base: &str, name: &str) -> Option<String> {
    if raw
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|properties| properties.contains_key(name))
    {
        return Some(crate::util::join_key(
            &crate::util::join_path(base, "properties"),
            name,
        ));
    }
    let branches = raw.get("allOf").and_then(serde_json::Value::as_array)?;
    for (index, branch) in branches.iter().enumerate() {
        let path =
            crate::util::join_path(&crate::util::join_path(base, "allOf"), &index.to_string());
        if let Some(found) = find_schema_property(branch, &path, name) {
            return Some(found);
        }
    }
    None
}

/// Find a keyword source path across a set of raw `allOf` branches.
fn find_branch_schema_key(branches: &[serde_json::Value], base: &str, key: &str) -> Option<String> {
    for (index, branch) in branches.iter().enumerate() {
        let path =
            crate::util::join_path(&crate::util::join_path(base, "allOf"), &index.to_string());
        if let Some(found) = find_schema_key(branch, &path, key) {
            return Some(found);
        }
    }
    None
}

/// Find a property source path across a set of raw `allOf` branches.
fn find_branch_schema_property(
    branches: &[serde_json::Value],
    base: &str,
    name: &str,
) -> Option<String> {
    for (index, branch) in branches.iter().enumerate() {
        let path =
            crate::util::join_path(&crate::util::join_path(base, "allOf"), &index.to_string());
        if let Some(found) = find_schema_property(branch, &path, name) {
            return Some(found);
        }
    }
    None
}

fn merge_schema_object(
    dest: &mut serde_json::Map<String, serde_json::Value>,
    src: &serde_json::Map<String, serde_json::Value>,
    _path: &str,
    source_path: &str,
    raw_branch: &serde_json::Value,
    raw_branch_path: &str,
    ctx: &mut Ctx<'_>,
) {
    for (key, value) in src {
        match key.as_str() {
            "properties" => {
                let dest_properties = dest
                    .entry("properties")
                    .or_insert_with(|| serde_json::Value::Object(Default::default()));
                if let (Some(dest), Some(src)) =
                    (dest_properties.as_object_mut(), value.as_object())
                {
                    for (name, value) in src {
                        if let Some(existing) = dest.get(name)
                            && existing != value
                        {
                            let property_path =
                                find_schema_property(raw_branch, raw_branch_path, name)
                                    .unwrap_or_else(|| {
                                        crate::util::join_key(
                                            &crate::util::join_path(source_path, "properties"),
                                            name,
                                        )
                                    });
                            ctx.losses.approximated(
                                property_path,
                                "conflicting `allOf` property schemas; the first definition was kept",
                                None,
                            );
                            continue;
                        }
                        dest.insert(name.clone(), value.clone());
                    }
                }
            }
            "required" => {
                let dest_required = dest
                    .entry("required")
                    .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let (Some(dest), Some(src)) = (dest_required.as_array_mut(), value.as_array()) {
                    for item in src {
                        if !dest.contains(item) {
                            dest.push(item.clone());
                        }
                    }
                }
            }
            _ => {
                if key == "anyOf" && (dest.contains_key("type") || dest.contains_key("properties"))
                {
                    ctx.losses.approximated(
                        crate::util::join_path(source_path, "anyOf"),
                        "an `allOf` branch `anyOf` cannot be combined with object type/properties in Anthropic structured outputs; it was dropped",
                        Some(value),
                    );
                    continue;
                }
                if let Some(existing) = dest.get(key)
                    && existing != value
                {
                    ctx.losses.approximated(
                        source_path,
                        format!(
                            "conflicting `allOf` branch value for `{key}`; the first definition was kept"
                        ),
                        Some(value),
                    );
                    continue;
                }
                dest.insert(key.clone(), value.clone());
            }
        }
    }
}

fn json_value_type(value: &serde_json::Value) -> Option<&'static str> {
    match value {
        serde_json::Value::Null => Some("null"),
        serde_json::Value::Bool(_) => Some("boolean"),
        serde_json::Value::Number(_) => Some("number"),
        serde_json::Value::String(_) => Some("string"),
        serde_json::Value::Array(_) => Some("array"),
        serde_json::Value::Object(_) => Some("object"),
    }
}

fn is_nullable(schema: &serde_json::Value) -> bool {
    match schema {
        serde_json::Value::Object(map) => {
            map.get("type").and_then(serde_json::Value::as_str) == Some("null")
                || map
                    .get("anyOf")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|items| {
                        items.iter().any(|item| {
                            item.get("type").and_then(serde_json::Value::as_str) == Some("null")
                        })
                    })
        }
        serde_json::Value::Array(items) => items.iter().any(is_nullable),
        _ => false,
    }
}

/// Remove `$ref` keywords that participate in a reference cycle; Anthropic
/// structured outputs reject recursive schemas while OpenAI permits them.
pub(crate) fn strip_recursive_refs(schema: &mut serde_json::Value, path: &str, ctx: &mut Ctx<'_>) {
    let root = schema.clone();
    let mut refs = Vec::new();
    collect_refs(&root, &mut refs);
    refs.sort();
    refs.dedup();
    let cyclic: std::collections::HashSet<String> = refs
        .into_iter()
        .filter(|reference| {
            ref_reaches(
                &root,
                reference,
                reference,
                &mut std::collections::HashSet::new(),
                0,
            )
        })
        .collect();
    if cyclic.is_empty() {
        return;
    }
    remove_cyclic_refs(schema, &cyclic, path, ctx);
}

fn collect_refs(value: &serde_json::Value, refs: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(reference) = map.get("$ref").and_then(serde_json::Value::as_str) {
                refs.push(reference.to_owned());
            }
            for value in map.values() {
                collect_refs(value, refs);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_refs(item, refs);
            }
        }
        _ => {}
    }
}

fn resolve_schema_pointer<'a>(
    root: &'a serde_json::Value,
    reference: &str,
) -> Option<&'a serde_json::Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    let mut current = root;
    for token in pointer.trim_start_matches('/').split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        current = match current {
            serde_json::Value::Object(map) => map.get(&token)?,
            serde_json::Value::Array(items) => items.get(token.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn ref_reaches(
    root: &serde_json::Value,
    reference: &str,
    target: &str,
    visited: &mut std::collections::HashSet<String>,
    depth: usize,
) -> bool {
    if depth > 64 || !visited.insert(reference.to_owned()) {
        return false;
    }
    let Some(resolved) = resolve_schema_pointer(root, reference) else {
        return false;
    };
    let mut children = Vec::new();
    collect_refs(resolved, &mut children);
    for child in children {
        if child == target || ref_reaches(root, &child, target, visited, depth + 1) {
            return true;
        }
    }
    false
}

fn remove_cyclic_refs(
    value: &mut serde_json::Value,
    cyclic: &std::collections::HashSet<String>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(reference) = map.get("$ref").and_then(serde_json::Value::as_str)
                && cyclic.contains(reference)
            {
                map.remove("$ref");
                ctx.losses.approximated(
                    crate::util::join_path(path, "$ref"),
                    "Anthropic structured outputs do not support recursive schemas; the reference was removed",
                    None,
                );
            }
            for (key, value) in map.iter_mut() {
                remove_cyclic_refs(value, cyclic, &crate::util::join_key(path, key), ctx);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                remove_cyclic_refs(
                    item,
                    cyclic,
                    &crate::util::join_path(path, &index.to_string()),
                    ctx,
                );
            }
        }
        _ => {}
    }
}

/// Number of optional object properties in a schema (Anthropic limit: 24).
pub(crate) fn anthropic_schema_optional_properties(schema: &serde_json::Value) -> usize {
    let serde_json::Value::Object(map) = schema else {
        return 0;
    };
    let mut count = 0;
    if let Some(properties) = map.get("properties").and_then(serde_json::Value::as_object) {
        let required: std::collections::HashSet<&str> = map
            .get("required")
            .and_then(serde_json::Value::as_array)
            .map(|items| items.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default();
        count += properties
            .keys()
            .filter(|name| !required.contains(name.as_str()))
            .count();
    }
    for key in ["properties", "$defs", "definitions"] {
        if let Some(serde_json::Value::Object(entries)) = map.get(key) {
            for value in entries.values() {
                count += anthropic_schema_optional_properties(value);
            }
        }
    }
    for key in ["items", "anyOf", "oneOf", "allOf", "prefixItems"] {
        match map.get(key) {
            Some(serde_json::Value::Array(items)) => {
                for item in items {
                    count += anthropic_schema_optional_properties(item);
                }
            }
            Some(value) if value.is_object() => {
                count += anthropic_schema_optional_properties(value);
            }
            _ => {}
        }
    }
    count
}

/// Number of union-typed object properties (Anthropic limit: 16).
pub(crate) fn anthropic_schema_union_properties(schema: &serde_json::Value) -> usize {
    let serde_json::Value::Object(map) = schema else {
        return 0;
    };
    let mut count = map
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .map(|properties| {
            properties
                .values()
                .filter(|property| {
                    property.get("anyOf").is_some()
                        || property.get("oneOf").is_some()
                        || property
                            .get("type")
                            .is_some_and(serde_json::Value::is_array)
                })
                .count()
        })
        .unwrap_or(0);
    for key in ["properties", "$defs", "definitions"] {
        if let Some(serde_json::Value::Object(entries)) = map.get(key) {
            for value in entries.values() {
                count += anthropic_schema_union_properties(value);
            }
        }
    }
    for key in ["items", "anyOf", "oneOf", "allOf", "prefixItems"] {
        match map.get(key) {
            Some(serde_json::Value::Array(items)) => {
                for item in items {
                    count += anthropic_schema_union_properties(item);
                }
            }
            Some(value) if value.is_object() => {
                count += anthropic_schema_union_properties(value);
            }
            _ => {}
        }
    }
    count
}

fn schema_has_composition(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.contains_key("$ref") || map.contains_key("anyOf") || map.contains_key("allOf")
    })
}

fn all_of_conflicts(
    base: &serde_json::Map<String, serde_json::Value>,
    branches: &[serde_json::Value],
) -> bool {
    let mut scalars: Vec<(&str, &serde_json::Value)> = base
        .iter()
        .filter(|(key, _)| key.as_str() != "allOf")
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    let mut properties: Vec<(&str, &serde_json::Value)> = base
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.as_str(), value))
                .collect()
        })
        .unwrap_or_default();
    for branch in branches {
        let serde_json::Value::Object(branch) = branch else {
            continue;
        };
        for (key, value) in branch {
            if key == "required" || key == "allOf" {
                continue;
            }
            if key == "properties" {
                if let Some(entries) = value.as_object() {
                    for (name, value) in entries {
                        if let Some((_, existing)) = properties
                            .iter()
                            .find(|(existing, _)| *existing == name.as_str())
                        {
                            if *existing != value {
                                return true;
                            }
                        } else {
                            properties.push((name, value));
                        }
                    }
                }
                continue;
            }
            if let Some((_, existing)) = scalars
                .iter()
                .find(|(existing, _)| *existing == key.as_str())
            {
                if *existing != value {
                    return true;
                }
            } else {
                scalars.push((key, value));
            }
        }
    }
    false
}

pub(crate) fn anthropic_json_schema(
    schema: &serde_json::Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> serde_json::Value {
    let serde_json::Value::Object(map) = schema else {
        return schema.clone();
    };
    let mut out = map.clone();
    let merged_branches = merge_anthropic_composition(&mut out, path, ctx);
    strip_anthropic_unsupported(&mut out, path, ctx);
    recurse_anthropic_schema(&mut out, path, ctx);
    enforce_anthropic_object_strictness(&mut out, map, &merged_branches, path, ctx);
    serde_json::Value::Object(out)
}

fn merge_anthropic_composition(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Vec<serde_json::Value> {
    let mut merged_branches = Vec::new();
    if let Some(reference) = out
        .get("$ref")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        && !reference.starts_with('#')
    {
        out.remove("$ref");
        ctx.losses.approximated(
            crate::util::join_path(path, "$ref"),
            "Anthropic structured outputs do not support external `$ref` URLs; the reference was removed",
            Some(&serde_json::Value::String(reference)),
        );
    }
    let all_of = out
        .get("allOf")
        .and_then(serde_json::Value::as_array)
        .cloned();
    if let Some(branches) = all_of
        && (all_of_conflicts(out, &branches)
            || (branches.len() >= 2 && branches.iter().any(schema_has_composition)))
    {
        out.remove("allOf");
        ctx.losses.approximated(
            crate::util::join_path(path, "allOf"),
            "conflicting `allOf` branches were merged into the schema",
            Some(&serde_json::Value::Array(branches.clone())),
        );
        merged_branches = branches.clone();
        for (index, raw_branch) in branches.iter().enumerate() {
            let branch_path =
                crate::util::join_path(&crate::util::join_path(path, "allOf"), &index.to_string());
            let branch = anthropic_json_schema(raw_branch, &branch_path, ctx);
            if let serde_json::Value::Object(branch) = branch {
                merge_schema_object(
                    out,
                    &branch,
                    path,
                    &branch_path,
                    raw_branch,
                    &branch_path,
                    ctx,
                );
            }
        }
    }
    merged_branches
}

fn strip_anthropic_unsupported(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    // Anthropic structured outputs do not support these JSON Schema keywords.
    for key in [
        "oneOf",
        "not",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
        "maxItems",
        "uniqueItems",
        "minProperties",
        "maxProperties",
        "minLength",
        "maxLength",
        "contains",
        "prefixItems",
        "dependentRequired",
        "dependentSchemas",
        "if",
        "then",
        "else",
        "patternProperties",
        "propertyNames",
    ] {
        if let Some(value) = out.remove(key) {
            ctx.losses.approximated(
                crate::util::join_path(path, key),
                format!(
                    "Anthropic structured outputs do not support `{key}`; the keyword was dropped"
                ),
                Some(&value),
            );
        }
    }
    let pattern = out
        .get("pattern")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if let Some(pattern) = pattern
        && [
            "(?=", "(?!", "(?<=", "(?<!", "(?>", "(?P=", "\\1", "\\2", "\\3", "\\4", "\\5", "\\6",
            "\\7", "\\8", "\\9", "\\b", "\\B",
        ]
        .iter()
        .any(|feature| pattern.contains(feature))
    {
        let value = out.remove("pattern").unwrap_or(serde_json::Value::Null);
        ctx.losses.approximated(
            crate::util::join_path(path, "pattern"),
            "Anthropic structured outputs do not support advanced regular-expression features; the pattern was dropped",
            Some(&value),
        );
    }
    if let Some(values) = out.get("enum").and_then(serde_json::Value::as_array)
        && values
            .iter()
            .any(|value| value.is_object() || value.is_array())
    {
        let value = out.remove("enum").unwrap_or(serde_json::Value::Null);
        ctx.losses.approximated(
            crate::util::join_path(path, "enum"),
            "Anthropic structured outputs only support scalar enum values; the enum was dropped",
            Some(&value),
        );
    }
    if out
        .get("const")
        .is_some_and(|value| value.is_object() || value.is_array())
    {
        let value = out.remove("const").unwrap_or(serde_json::Value::Null);
        ctx.losses.approximated(
            crate::util::join_path(path, "const"),
            "Anthropic structured outputs only support scalar const values; the constraint was dropped",
            Some(&value),
        );
    }
    if let Some(value) = out.remove("maxContains") {
        ctx.losses.approximated(
            crate::util::join_path(path, "maxContains"),
            "Anthropic structured outputs do not support `contains` constraints; `maxContains` was dropped",
            Some(&value),
        );
    }
    if let Some(value) = out.remove("minContains") {
        ctx.losses.approximated(
            crate::util::join_path(path, "minContains"),
            "Anthropic structured outputs do not support `contains` constraints; `minContains` was dropped",
            Some(&value),
        );
    }
    let supported_format = out
        .get("format")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if let Some(format) = supported_format {
        const SUPPORTED_FORMATS: &[&str] = &[
            "date-time",
            "time",
            "date",
            "duration",
            "email",
            "hostname",
            "ipv4",
            "ipv6",
            "uuid",
            "uri",
        ];
        if !SUPPORTED_FORMATS.contains(&format.as_str()) {
            let value = out.remove("format").unwrap_or(serde_json::Value::Null);
            ctx.losses.approximated(
                crate::util::join_path(path, "format"),
                format!(
                    "Anthropic structured outputs do not support string format `{format}`; the constraint was dropped"
                ),
                Some(&value),
            );
        }
    }
    if (out.contains_key("type") || out.contains_key("properties"))
        && let Some(value) = out.remove("anyOf")
    {
        ctx.losses.approximated(
            crate::util::join_path(path, "anyOf"),
            "Anthropic structured outputs cannot combine `anyOf` with `type`/`properties`; the union was dropped",
            Some(&value),
        );
    }
    if let Some(min_items) = out.get("minItems").and_then(serde_json::Value::as_u64)
        && min_items > 1
    {
        let value = out.remove("minItems").unwrap_or(serde_json::Value::Null);
        ctx.losses.approximated(
            crate::util::join_path(path, "minItems"),
            "Anthropic structured outputs only support `minItems` 0 or 1; the constraint was dropped",
            Some(&value),
        );
    }
}

fn recurse_anthropic_schema(
    out: &mut serde_json::Map<String, serde_json::Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    for key in ["properties", "$defs", "definitions"] {
        if let Some(serde_json::Value::Object(entries)) = out.get_mut(key) {
            for (name, value) in entries.iter_mut() {
                *value = anthropic_json_schema(
                    value,
                    &crate::util::join_key(&crate::util::join_path(path, key), name),
                    ctx,
                );
            }
        }
    }
    for key in [
        "items",
        "additionalProperties",
        "not",
        "contains",
        "propertyNames",
    ] {
        if let Some(value) = out.get_mut(key)
            && (value.is_object() || value.is_array())
        {
            *value = anthropic_json_schema(value, &crate::util::join_path(path, key), ctx);
        }
    }
    for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(serde_json::Value::Array(items)) = out.get_mut(key) {
            for (index, value) in items.iter_mut().enumerate() {
                *value = anthropic_json_schema(
                    value,
                    &crate::util::join_path(&crate::util::join_path(path, key), &index.to_string()),
                    ctx,
                );
            }
        }
    }
}

fn enforce_anthropic_object_strictness(
    out: &mut serde_json::Map<String, serde_json::Value>,
    map: &serde_json::Map<String, serde_json::Value>,
    merged_branches: &[serde_json::Value],
    path: &str,
    ctx: &mut Ctx<'_>,
) {
    let is_object = out.get("type").and_then(serde_json::Value::as_str) == Some("object")
        || out.contains_key("properties");
    if !is_object {
        return;
    }
    match out.get("additionalProperties") {
        Some(serde_json::Value::Bool(false)) => {}
        Some(value) => {
            let value = value.clone();
            let value_path = if map.contains_key("additionalProperties") {
                crate::util::join_path(path, "additionalProperties")
            } else {
                find_branch_schema_key(merged_branches, path, "additionalProperties")
                    .unwrap_or_else(|| path.to_owned())
            };
            ctx.losses.approximated(
                value_path,
                "Anthropic structured outputs require additionalProperties:false; the open object was closed",
                Some(&value),
            );
            out.insert(
                "additionalProperties".into(),
                serde_json::Value::Bool(false),
            );
        }
        None => {
            ctx.losses.synthesized(
                path,
                "Anthropic structured outputs require additionalProperties:false; it was added",
                None,
            );
            out.insert(
                "additionalProperties".into(),
                serde_json::Value::Bool(false),
            );
        }
    }
}

pub(crate) fn read_reasoning(
    map: &serde_json::Map<String, Value>,
    options: &ConversionOptions,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<(String, String)> {
    if thinking_field(options).is_none() {
        let fields = ["reasoning_content", "reasoning"];
        for field in fields {
            if let Some(value) = map.get(field) {
                ctx.losses.dropped(
                    crate::util::join_path(path, field),
                    format!(
                        "reasoning field `{field}` was discarded because the OpenAI reasoning field is disabled or its configured name is reserved"
                    ),
                    Some(value),
                );
            }
        }
        return None;
    }

    let preferred = thinking_field(options)?;
    let mut ordered = vec![preferred];
    for alias in ["reasoning_content", "reasoning"] {
        if alias != preferred {
            ordered.push(alias);
        }
    }

    for field in &ordered {
        if let Some(Value::String(text)) = map.get(*field) {
            for other in &ordered {
                if other != field
                    && let Some(value) = map.get(*other)
                {
                    ctx.losses.dropped(
                        crate::util::join_path(path, other),
                        format!(
                            "additional reasoning field `{other}` was ignored in favor of `{field}`"
                        ),
                        Some(value),
                    );
                }
            }
            return Some((text.clone(), (*field).to_owned()));
        }
    }

    for field in &ordered {
        if let Some(value) = map.get(*field)
            && !value.is_null()
            && !value.is_string()
        {
            ctx.losses.invalid(
                crate::util::join_path(path, field),
                format!(
                    "reasoning field `{field}` is not a string (found {})",
                    crate::util::type_name(value)
                ),
                Some(value),
            );
        }
    }
    None
}

/// Filename extensions that unambiguously contain UTF-8 text/code.
const TEXT_FILE_EXTENSIONS: &[&str] = &[
    ".txt",
    ".md",
    ".markdown",
    ".rst",
    ".json",
    ".json5",
    ".jsonl",
    ".ndjson",
    ".geojson",
    ".csv",
    ".tsv",
    ".iif",
    ".html",
    ".htm",
    ".xml",
    ".yaml",
    ".yml",
    ".toml",
    ".ini",
    ".cfg",
    ".conf",
    ".log",
    ".tex",
    ".py",
    ".pyi",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".tsx",
    ".jsx",
    ".vue",
    ".svelte",
    ".astro",
    ".java",
    ".c",
    ".h",
    ".cc",
    ".cpp",
    ".cxx",
    ".hpp",
    ".cs",
    ".go",
    ".rs",
    ".rb",
    ".php",
    ".sh",
    ".bash",
    ".zsh",
    ".fish",
    ".bat",
    ".ps1",
    ".vbs",
    ".sql",
    ".css",
    ".scss",
    ".sass",
    ".less",
    ".lua",
    ".r",
    ".swift",
    ".kt",
    ".kts",
    ".scala",
    ".pl",
    ".pm",
    ".dart",
    ".ex",
    ".exs",
    ".erl",
    ".hrl",
    ".hs",
    ".lhs",
    ".clj",
    ".cljs",
    ".groovy",
    ".gradle",
    ".proto",
    ".graphql",
    ".gql",
    ".tf",
    ".tfvars",
    ".hcl",
    ".dockerfile",
    ".makefile",
    ".mk",
    ".asm",
    ".s",
    ".jinja",
    ".j2",
    ".erb",
    ".twig",
    ".pug",
    ".jade",
    ".handlebars",
    ".hbs",
    ".mustache",
    ".liquid",
];

pub(crate) fn infer_media_type_hint(name: Option<&str>, data_is_base64: bool) -> Option<String> {
    let name = name?.to_ascii_lowercase();
    let (media_type, _is_image) = if name.ends_with(".pdf") {
        ("application/pdf", false)
    } else if name.ends_with(".png") {
        ("image/png", true)
    } else if name.ends_with(".jpg") || name.ends_with(".jpeg") {
        ("image/jpeg", true)
    } else if name.ends_with(".gif") {
        ("image/gif", true)
    } else if name.ends_with(".webp") {
        ("image/webp", true)
    } else if TEXT_FILE_EXTENSIONS
        .iter()
        .any(|extension| name.ends_with(extension))
    {
        ("text/plain", false)
    } else if data_is_base64 {
        ("application/octet-stream", false)
    } else {
        return None;
    };
    Some(media_type.to_owned())
}

pub(crate) fn is_image_media_type(media_type: &str) -> bool {
    matches!(
        media_type,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

pub(crate) fn error_type_to_anthropic(kind: &str, path: &str, ctx: &mut Ctx<'_>) -> String {
    match kind {
        "invalid_request_error"
        | "authentication_error"
        | "permission_error"
        | "not_found_error"
        | "rate_limit_error"
        | "api_error"
        | "overloaded_error"
        | "billing_error"
        | "timeout_error"
        | "request_too_large" => kind.into(),
        "insufficient_quota" => {
            ctx.losses.approximated(
                path,
                "OpenAI `insufficient_quota` mapped to Anthropic `billing_error`",
                None,
            );
            "billing_error".into()
        }
        "rate_limit_exceeded" => {
            ctx.losses.approximated(
                path,
                "OpenAI `rate_limit_exceeded` mapped to Anthropic `rate_limit_error`",
                None,
            );
            "rate_limit_error".into()
        }
        "server_error" => {
            ctx.losses.approximated(
                path,
                "OpenAI `server_error` mapped to Anthropic `api_error`",
                None,
            );
            "api_error".into()
        }
        other => {
            ctx.losses.approximated(
                path,
                format!("unknown OpenAI error type `{other}` mapped to `api_error`"),
                None,
            );
            "api_error".into()
        }
    }
}

/// Preserve a valid Anthropic error type, sanitizing unknown values so the
/// emitted body stays schema-valid.
pub(crate) fn anthropic_error_type_passthrough(
    kind: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> String {
    match kind {
        "invalid_request_error"
        | "authentication_error"
        | "permission_error"
        | "not_found_error"
        | "rate_limit_error"
        | "api_error"
        | "overloaded_error"
        | "billing_error"
        | "timeout_error"
        | "request_too_large"
        | "conflict_error" => kind.into(),
        other => {
            ctx.losses.approximated(
                path,
                format!("unknown Anthropic error type `{other}` mapped to `api_error`"),
                None,
            );
            "api_error".into()
        }
    }
}

pub(crate) fn error_type_to_openai(kind: &str, path: &str, ctx: &mut Ctx<'_>) -> String {
    match kind {
        "invalid_request_error"
        | "authentication_error"
        | "permission_error"
        | "not_found_error"
        | "rate_limit_error"
        | "api_error"
        | "overloaded_error" => kind.into(),
        "billing_error" => {
            ctx.losses.approximated(
                path,
                "Anthropic `billing_error` mapped to OpenAI `insufficient_quota`",
                None,
            );
            "insufficient_quota".into()
        }
        "rate_limit_exceeded" => {
            ctx.losses.approximated(
                path,
                "OpenAI `rate_limit_exceeded` mapped to `rate_limit_error`",
                None,
            );
            "rate_limit_error".into()
        }
        "request_too_large" | "conflict_error" => {
            ctx.losses.approximated(
                path,
                format!("Anthropic `{kind}` mapped to OpenAI `invalid_request_error`"),
                None,
            );
            "invalid_request_error".into()
        }
        "timeout_error" => {
            ctx.losses.approximated(
                path,
                "Anthropic `timeout_error` mapped to OpenAI `api_error`",
                None,
            );
            "api_error".into()
        }
        other => {
            ctx.losses.approximated(
                path,
                format!("unknown Anthropic error type `{other}` mapped to `api_error`"),
                None,
            );
            "api_error".into()
        }
    }
}
