use serde_json::Value;

use crate::{
    ConversionOptions, Error, Loss,
    ir::{self, Effort, ServiceTier, StopReason},
    sse::SseEvent,
    util::Ctx,
};

pub(crate) mod anthropic_messages;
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

pub(crate) fn read_reasoning(
    map: &serde_json::Map<String, Value>,
    options: &ConversionOptions,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<(String, String)> {
    if thinking_field(options).is_none() {
        let mut fields = vec!["reasoning_content", "reasoning"];
        if let crate::ThinkingField::Custom(name) = &options.thinking {
            fields.push(name.as_str());
        }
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
    } else if name.ends_with(".txt")
        || name.ends_with(".md")
        || name.ends_with(".json")
        || name.ends_with(".csv")
        || name.ends_with(".html")
        || name.ends_with(".xml")
        || name.ends_with(".yaml")
        || name.ends_with(".yml")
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
