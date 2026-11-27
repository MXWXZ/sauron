use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{effort_to_anthropic, service_tier_to_anthropic_request},
    ir::{
        Block, Effort, Message, OutputFormat, ReasoningMode, Request, Role, ServiceTier, TextBlock,
        Tool, ToolChoice, ToolKind, ToolResultBlock,
    },
    util::{
        Ctx, as_array, as_object, as_str, get_array, get_bool, get_number, get_object, get_string,
        get_u64, join_path, required_string, type_name,
    },
};

use super::content::{
    BlockContext, decode_block, decode_cache_control, decode_text_block, encode_block,
    encode_cache_control, encode_text_block,
};

const REQUEST_KEYS: &[&str] = &[
    "model",
    "messages",
    "system",
    "max_tokens",
    "temperature",
    "top_p",
    "top_k",
    "stop_sequences",
    "stream",
    "tools",
    "tool_choice",
    "thinking",
    "output_config",
    "metadata",
    "service_tier",
    "cache_control",
    "container",
    "mcp_servers",
    "context_management",
    "diagnostics",
    "inference_geo",
    "speed",
    "user_profile_id",
    "workspace_id",
];

const MESSAGE_KEYS: &[&str] = &["role", "content"];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Request, Error> {
    let map = as_object(value, "", ctx)?;
    let max_tokens = get_u64(map, "max_tokens", "", ctx)?
        .ok_or_else(|| ctx.invalid("/max_tokens", "missing required field"))?;
    // Anthropic documents `max_tokens: 0` as a cache-only prewarm request.
    let prewarm = max_tokens == 0;
    let mut request = Request {
        model: required_string(map, "model", "", ctx)?,
        max_tokens: (!prewarm).then_some(max_tokens),
        max_tokens_source_path: "/max_tokens".into(),
        prewarm,
        stream: get_bool(map, "stream", "", ctx)?.unwrap_or(false),
        temperature: get_number(map, "temperature", "", ctx)?,
        top_p: get_number(map, "top_p", "", ctx)?,
        top_k: get_u64(map, "top_k", "", ctx)?,
        store: Some(false),
        ..Request::default()
    };
    if let Some(temperature) = &request.temperature
        && !temperature
            .as_f64()
            .is_some_and(|value| (0.0..=2.0).contains(&value))
    {
        return Err(ctx.invalid("/temperature", "temperature must be between 0 and 2"));
    }
    if let Some(top_p) = &request.top_p
        && !top_p
            .as_f64()
            .is_some_and(|value| (0.0..=1.0).contains(&value))
    {
        return Err(ctx.invalid("/top_p", "top_p must be between 0 and 1"));
    }
    if request.top_k == Some(0) {
        return Err(ctx.invalid("/top_k", "top_k must be greater than 0"));
    }

    if let Some(stop) = map.get("stop_sequences").filter(|value| !value.is_null()) {
        let stops = as_array(stop, "/stop_sequences", ctx)?;
        for (index, value) in stops.iter().enumerate() {
            request.stop_sequences.push(
                as_str(
                    value,
                    &join_path("/stop_sequences", &index.to_string()),
                    ctx,
                )?
                .to_owned(),
            );
        }
    }

    if let Some(system) = map.get("system").filter(|value| !value.is_null()) {
        request.system = decode_system(system, "/system", ctx)?;
    }

    let messages = get_array(map, "messages", "", ctx)?
        .ok_or_else(|| ctx.invalid("/messages", "missing required field"))?;
    if messages.is_empty() {
        return Err(ctx.invalid("/messages", "at least one message is required"));
    }
    for (index, value) in messages.iter().enumerate() {
        request
            .messages
            .push(decode_message(value, &format!("/messages/{index}"), ctx)?);
    }
    // Anthropic gives a trailing assistant message special prefill semantics:
    // generation continues from it instead of starting a new turn.
    request.prefill = request
        .messages
        .last()
        .is_some_and(|message| message.role == Role::Assistant);

    decode_tools(map, &mut request, ctx)?;

    if let Some(thinking) = map.get("thinking").filter(|value| !value.is_null()) {
        decode_thinking(thinking, &mut request, "/thinking", ctx)?;
    }
    if let Some(config) = map.get("output_config").filter(|value| !value.is_null()) {
        decode_output_config(config, &mut request, "/output_config", ctx)?;
    }

    decode_metadata(map, &mut request, ctx)?;

    decode_service_speed(map, &mut request, ctx)?;

    if map
        .get("cache_control")
        .is_some_and(|value| !value.is_null())
    {
        request.cache = decode_cache_control(map, "", ctx)?;
    }

    if let Some(diagnostics) = get_object(map, "diagnostics", "", ctx)? {
        let comparison_path = if diagnostics
            .get("previous_message_id")
            .is_some_and(Value::is_string)
        {
            "/diagnostics/previous_message_id"
        } else {
            "/diagnostics"
        };
        let response_id = match diagnostics.get("previous_message_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id.clone()),
            Some(other) => {
                ctx.losses.invalid(
                    comparison_path,
                    "`previous_message_id` must be a string or null",
                    Some(other),
                );
                None
            }
        };
        request.cache_comparison = Some(crate::ir::CacheComparison {
            response_id,
            source_path: comparison_path.into(),
        });
        ctx.unknown_fields(diagnostics, &["previous_message_id"], "/diagnostics");
    }

    for field in [
        "container",
        "mcp_servers",
        "context_management",
        "inference_geo",
        "user_profile_id",
        "workspace_id",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("", field),
                format!("field `{field}` has no representation in {}", ctx.to),
                Some(value),
            );
        }
    }

    ctx.unknown_fields(map, REQUEST_KEYS, "");
    Ok(request)
}

fn decode_tools(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(tools) = get_array(map, "tools", "", ctx)? {
        for (index, tool) in tools.iter().enumerate() {
            let path = format!("/tools/{index}");
            let kind = tool.get("type").and_then(Value::as_str).unwrap_or_default();
            if kind.starts_with("web_search_") {
                if request.web_search_tool.is_some() {
                    ctx.losses.dropped(
                        &path,
                        "duplicate hosted web-search tool; only the first one was kept",
                        Some(tool),
                    );
                } else {
                    request.web_search_tool = Some(decode_web_search_tool(tool, &path, ctx)?);
                }
                continue;
            }
            request.tools.push(decode_tool(tool, &path, ctx)?);
        }
    }
    if let Some(choice) = map.get("tool_choice").filter(|value| !value.is_null()) {
        let (choice, disable_parallel) = decode_tool_choice(choice, "/tool_choice", ctx)?;
        request.tool_choice = choice;
        if let Some(ToolChoice::Specific { name }) = &request.tool_choice
            && name == "web_search"
            && request.web_search_tool.is_some()
            && !request.tools.iter().any(|tool| {
                tool.name == "web_search"
                    && matches!(tool.kind, ToolKind::Function | ToolKind::Custom)
            })
        {
            // Anthropic's named tool choice can target the hosted web-search
            // tool; keep that provenance so a same-named client tool is never
            // selected by mistake.
            request.tool_choice = Some(ToolChoice::Hosted {
                name: "web_search".into(),
            });
        }
        if let Some(disable) = disable_parallel {
            request.parallel_tool_calls = Some(!disable);
        }
    }
    Ok(())
}

fn decode_metadata(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(metadata) = get_object(map, "metadata", "", ctx)? {
        for (key, value) in metadata {
            if key == "user_id" {
                if let Some(user_id) = value.as_str() {
                    request.metadata_user_id = Some(user_id.to_owned());
                    request.metadata_user_id_path = "/metadata/user_id".into();
                } else if !value.is_null() {
                    ctx.losses.invalid(
                        "/metadata/user_id",
                        "metadata user_id must be a string",
                        Some(value),
                    );
                }
            } else {
                ctx.losses.dropped(
                    crate::util::join_key("/metadata", key),
                    "OpenAI only supports a single user identifier; this metadata key was dropped",
                    Some(value),
                );
            }
        }
    }
    Ok(())
}

fn decode_service_speed(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(tier) = get_string(map, "service_tier", "", ctx)? {
        request.service_tier = match tier.as_str() {
            "auto" => Some(ServiceTier::Auto),
            "standard_only" => Some(ServiceTier::StandardOnly),
            other => {
                ctx.losses.dropped(
                    "/service_tier",
                    format!("unknown Anthropic service tier `{other}`"),
                    None,
                );
                None
            }
        };
    }
    if let Some(speed) = get_string(map, "speed", "", ctx)? {
        request.speed = match speed.as_str() {
            "standard" => Some(crate::ir::Speed::Standard),
            "fast" => Some(crate::ir::Speed::Fast),
            other => {
                ctx.losses
                    .dropped("/speed", format!("unknown Anthropic speed `{other}`"), None);
                None
            }
        };
    }
    Ok(())
}

fn decode_system(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Vec<TextBlock>, Error> {
    if let Some(text) = value.as_str() {
        return Ok(vec![TextBlock {
            text: text.to_owned(),
            source_path: path.to_owned(),
            ..Default::default()
        }]);
    }
    let items = as_array(value, path, ctx)?;
    let mut blocks = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(block) = decode_text_block(item, &join_path(path, &index.to_string()), ctx)? {
            blocks.push(block);
        }
    }
    Ok(blocks)
}

fn decode_message(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Message, Error> {
    let map = as_object(value, path, ctx)?;
    let role = match required_string(map, "role", path, ctx)?.as_str() {
        "user" => Role::User,
        "assistant" => Role::Assistant,
        "system" => Role::System,
        other => {
            return Err(ctx.invalid(
                &join_path(path, "role"),
                format!("unknown Anthropic message role `{other}`"),
            ));
        }
    };
    let content = map
        .get("content")
        .ok_or_else(|| ctx.invalid(path, "message is missing `content`"))?;
    let blocks = match content {
        Value::String(text) => vec![crate::ir::Block::Text(TextBlock {
            text: text.clone(),
            source_path: join_path(path, "content"),
            ..Default::default()
        })],
        Value::Array(items) => {
            let mut blocks = Vec::new();
            for (index, item) in items.iter().enumerate() {
                blocks.push(decode_block(
                    item,
                    &join_path(&join_path(path, "content"), &index.to_string()),
                    ctx,
                )?);
            }
            blocks
        }
        other => {
            return Err(ctx.invalid(
                &join_path(path, "content"),
                format!("expected string or array, found {}", type_name(other)),
            ));
        }
    };
    ctx.unknown_fields(map, MESSAGE_KEYS, path);
    Ok(Message {
        role,
        content: blocks,
        name: None,
        source_path: path.to_owned(),
    })
}

fn decode_web_search_tool(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<crate::ir::WebSearchTool, Error> {
    let map = as_object(value, path, ctx)?;
    let mut canonical = Map::new();
    canonical.insert("type".into(), Value::String("web_search".into()));
    if let Some(allowed) = map.get("allowed_domains").filter(|value| !value.is_null()) {
        canonical.insert("filters".into(), json!({"allowed_domains": allowed}));
    }
    if let Some(location) = map.get("user_location").filter(|value| !value.is_null()) {
        canonical.insert("user_location".into(), location.clone());
    }
    for field in [
        "blocked_domains",
        "cache_control",
        "defer_loading",
        "max_uses",
        "response_inclusion",
        "strict",
        "allowed_callers",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            if field == "response_inclusion" && value.as_str() == Some("full") {
                // `full` is the documented default and matches the target's
                // normal result inclusion.
                continue;
            }
            ctx.losses.dropped(
                join_path(path, field),
                format!(
                    "Anthropic web-search field `{field}` has no {} equivalent",
                    ctx.to
                ),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        map,
        &[
            "type",
            "name",
            "allowed_domains",
            "blocked_domains",
            "cache_control",
            "defer_loading",
            "max_uses",
            "response_inclusion",
            "strict",
            "allowed_callers",
            "user_location",
        ],
        path,
    );
    Ok(crate::ir::WebSearchTool {
        value: Value::Object(canonical),
        source_path: path.to_owned(),
    })
}

fn decode_tool(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Tool, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = get_string(map, "type", path, ctx)?;
    let marker = kind.clone();
    if let Some(kind) = kind
        && kind != "custom"
    {
        return Ok(Tool {
            name: String::new(),
            description: None,
            input_schema: Value::Object(Map::new()),
            strict: None,
            cache_control: None,
            kind: ToolKind::Server(value.clone()),
            custom_format: None,
            source_path: path.to_owned(),
            marker: None,
            defer_loading: None,
            allowed_callers: None,
        });
    }

    let name = required_string(map, "name", path, ctx)?;
    let description = get_string(map, "description", path, ctx)?;
    let input_schema = map
        .get("input_schema")
        .ok_or_else(|| ctx.invalid(path, "client tool is missing `input_schema`"))?
        .clone();
    as_object(&input_schema, &join_path(path, "input_schema"), ctx)?;
    let strict = get_bool(map, "strict", path, ctx)?;
    let cache_control = decode_cache_control(map, path, ctx)?;
    let defer_loading = get_bool(map, "defer_loading", path, ctx)?;
    let allowed_callers = crate::convert::decode_allowed_callers(map, path, ctx)?;
    for field in ["eager_input_streaming", "input_examples"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!(
                    "Anthropic tool field `{field}` has no {} equivalent",
                    ctx.to
                ),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        map,
        &[
            "name",
            "description",
            "input_schema",
            "strict",
            "cache_control",
            "allowed_callers",
            "defer_loading",
            "eager_input_streaming",
            "input_examples",
            "type",
        ],
        path,
    );
    Ok(Tool {
        name,
        description,
        input_schema,
        strict,
        cache_control,
        kind: ToolKind::Function,
        custom_format: None,
        source_path: path.to_owned(),
        marker,
        defer_loading,
        allowed_callers,
    })
}

fn decode_tool_choice(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<(Option<ToolChoice>, Option<bool>), Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let disable = get_bool(map, "disable_parallel_tool_use", path, ctx)?;
    let choice = match kind.as_str() {
        "none" => Some(ToolChoice::None),
        "auto" => Some(ToolChoice::Auto),
        "any" => Some(ToolChoice::Required),
        "tool" => Some(ToolChoice::Specific {
            name: required_string(map, "name", path, ctx)?,
        }),
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown Anthropic tool choice type `{other}`"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, &["type", "name", "disable_parallel_tool_use"], path);
    Ok((choice, disable))
}

fn decode_thinking(
    value: &Value,
    request: &mut Request,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    request.reasoning.mode = match kind.as_str() {
        "disabled" => Some(ReasoningMode::Disabled),
        "adaptive" => Some(ReasoningMode::Adaptive),
        "between_tools" => Some(ReasoningMode::BetweenTools),
        "enabled" => Some(ReasoningMode::Enabled {
            budget_tokens: get_u64(map, "budget_tokens", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "enabled thinking is missing `budget_tokens`"))?,
        }),
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown Anthropic thinking type `{other}`"),
                Some(value),
            );
            None
        }
    };
    let display = get_string(map, "display", path, ctx)?;
    if let Some(display) = &display
        && display != "summarized"
        && display != "omitted"
    {
        ctx.losses.dropped(
            join_path(path, "display"),
            format!("unknown Anthropic thinking display `{display}`"),
            map.get("display"),
        );
    }
    request.reasoning.display = display;
    ctx.unknown_fields(map, &["type", "budget_tokens", "display"], path);
    Ok(())
}

fn decode_output_config(
    value: &Value,
    request: &mut Request,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    let map = as_object(value, path, ctx)?;
    if let Some(effort) = get_string(map, "effort", path, ctx)? {
        request.reasoning.effort = match effort.as_str() {
            "low" => Some(Effort::Low),
            "medium" => Some(Effort::Medium),
            "high" => Some(Effort::High),
            "xhigh" => Some(Effort::Xhigh),
            "max" => Some(Effort::Max),
            other => {
                ctx.losses.dropped(
                    join_path(path, "effort"),
                    format!("unknown Anthropic effort `{other}`"),
                    map.get("effort"),
                );
                None
            }
        };
    }
    if let Some(format) = get_object(map, "format", path, ctx)? {
        let format_path = join_path(path, "format");
        let kind = required_string(format, "type", &format_path, ctx)?;
        if kind == "json_schema" {
            let schema = format
                .get("schema")
                .ok_or_else(|| ctx.invalid(&format_path, "json_schema format is missing `schema`"))?
                .clone();
            as_object(&schema, &join_path(&format_path, "schema"), ctx)?;
            request.output_format = Some(OutputFormat::JsonSchema {
                name: None,
                description: None,
                schema,
                strict: None,
            });
        } else {
            ctx.losses.dropped(
                &format_path,
                format!("unknown Anthropic output format `{kind}`"),
                Some(&Value::Object(format.clone())),
            );
        }
        ctx.unknown_fields(format, &["type", "schema"], &format_path);
    }
    ctx.unknown_fields(map, &["effort", "format"], path);
    Ok(())
}

fn encode_max_tokens(request: &Request, ctx: &mut Ctx<'_>) -> Value {
    if request.prewarm {
        // Anthropic's documented cache-only request uses `max_tokens: 0`.
        if let Some(limit) = request.max_tokens {
            let path = if request.max_tokens_source_path.is_empty() {
                crate::util::source_path(
                    ctx.from,
                    "max_tokens",
                    "max_completion_tokens",
                    "max_output_tokens",
                )
            } else {
                request.max_tokens_source_path.clone()
            };
            ctx.losses.dropped(
                path,
                "cache prewarm requests do not generate output; the token limit was dropped",
                Some(&Value::Number(limit.into())),
            );
        }
        return Value::Number(0.into());
    }
    match request.max_tokens {
        Some(0) => {
            let path = if request.max_tokens_source_path.is_empty() {
                crate::util::source_path(
                    ctx.from,
                    "max_tokens",
                    "max_completion_tokens",
                    "max_output_tokens",
                )
            } else {
                request.max_tokens_source_path.clone()
            };
            ctx.losses.invalid(
                path,
                "Anthropic requires `max_tokens` to be at least 1 outside cache prewarm requests; 1 was used",
                Some(&Value::Number(0.into())),
            );
            Value::Number(1.into())
        }
        Some(max_tokens) => Value::Number(max_tokens.into()),
        None => {
            let configured = ctx.options.default_max_tokens;
            let max_tokens = configured.max(1);
            if configured == 0 {
                ctx.losses.approximated(
                    "/max_tokens",
                    "default_max_tokens 0 is invalid for Anthropic (minimum 1); 1 was used",
                    None,
                );
            }
            ctx.losses.synthesized(
                "/max_tokens",
                format!("OpenAI request had no max token limit; Anthropic requires one, so {max_tokens} was used"),
                None,
            );
            Value::Number((max_tokens as u64).into())
        }
    }
}

/// Encode the Anthropic top-level `system` prompt and return how many leading
/// system/developer messages were folded into it.
fn encode_system_prompt(
    system_blocks: &[TextBlock],
    messages: &[Message],
    ctx: &mut Ctx<'_>,
) -> (Vec<Value>, usize) {
    let mut system = Vec::new();
    for (index, block) in system_blocks.iter().enumerate() {
        let fallback = join_path("/system", &index.to_string());
        let path = block.source_path_or(&fallback);
        if block.text.is_empty() {
            ctx.losses.invalid(
                path,
                "empty text blocks are not valid Anthropic request content; the block was dropped",
                None,
            );
            continue;
        }
        system.push(encode_text_block(block, path, ctx));
    }
    // Anthropic only has a top-level system prompt. Fold leading developer/system
    // messages into it; later system messages keep the pre-existing behavior.
    let mut leading_instructions = 0;
    while leading_instructions < messages.len()
        && matches!(
            messages[leading_instructions].role,
            Role::Developer | Role::System
        )
    {
        let message = &messages[leading_instructions];
        let fallback_path = format!("/messages/{leading_instructions}");
        let path = message.source_path_or(&fallback_path);
        if message.role == Role::Developer {
            ctx.losses.approximated(
                join_path(path, "role"),
                "OpenAI developer role mapped to the Anthropic system role",
                None,
            );
        }
        if message.name.is_some() {
            ctx.losses.dropped(
                join_path(path, "name"),
                "Anthropic system prompts have no per-message name field",
                None,
            );
        }
        for (block_index, block) in message.content.iter().enumerate() {
            let fallback = join_path(&join_path(path, "content"), &block_index.to_string());
            let block_path = block.source_path_or(&fallback);
            match block {
                Block::Text(text) => {
                    if text.text.is_empty() {
                        ctx.losses.invalid(
                            block_path,
                            "empty text blocks are not valid Anthropic request content; the block was dropped",
                            None,
                        );
                    } else {
                        system.push(encode_text_block(text, block_path, ctx));
                    }
                }
                other => ctx.losses.dropped(
                    block_path,
                    format!(
                        "only text blocks are valid in an Anthropic system prompt; dropped {}",
                        other.kind_name()
                    ),
                    None,
                ),
            }
        }
        leading_instructions += 1;
    }
    (system, leading_instructions)
}

fn encode_messages(
    messages: &[Message],
    leading_instructions: usize,
    prewarm: bool,
    ctx: &mut Ctx<'_>,
) -> Vec<Value> {
    let mut encoded_messages = Vec::new();
    let mut index = leading_instructions;
    while index < messages.len() {
        let role = messages[index].role;
        let first_index = index;
        let first_path = messages[index].source_path.clone();
        let mut content = Vec::new();
        if role == Role::User {
            // Combine consecutive user messages so all tool results for one assistant
            // turn live in the same Anthropic user message.
            while index < messages.len() && messages[index].role == Role::User {
                append_message_blocks(
                    &messages[index],
                    &format!("/messages/{index}"),
                    BlockContext::RequestUser,
                    &mut content,
                    ctx,
                );
                report_message_name(&messages[index], index, ctx);
                index += 1;
            }
        } else {
            let context = if role == Role::Assistant {
                BlockContext::RequestAssistant
            } else {
                BlockContext::RequestSystem
            };
            append_message_blocks(
                &messages[index],
                &format!("/messages/{index}"),
                context,
                &mut content,
                ctx,
            );
            report_message_name(&messages[index], index, ctx);
            index += 1;
        }
        let is_last = index == messages.len();
        if content.is_empty() {
            let path = if first_path.is_empty() {
                format!("/messages/{first_index}")
            } else {
                first_path
            };
            if role == Role::Assistant && !prewarm && is_last {
                if encoded_messages.is_empty() {
                    ctx.losses.synthesized(
                        &path,
                        "the only message is an empty assistant turn; a non-whitespace prefill placeholder was inserted to keep the request valid",
                        None,
                    );
                    content.push(json!({"type": "text", "text": "."}));
                } else {
                    ctx.losses.dropped(
                        &path,
                        "the trailing assistant turn has no content representable in Anthropic; the message was dropped instead of emitting an invalid prefill",
                        None,
                    );
                    continue;
                }
            } else {
                let (placeholder, description) = if prewarm {
                    (
                        "cache",
                        "cache prewarm request has no messages; a non-whitespace placeholder was inserted to keep the request valid",
                    )
                } else {
                    (
                        " ",
                        "all message content was dropped; a single-space text block was inserted to keep the message valid",
                    )
                };
                ctx.losses.synthesized(&path, description, None);
                // Anthropic requires `TextBlockParam.text` to be non-empty.
                content.push(json!({"type": "text", "text": placeholder}));
            }
        }
        if encoded_messages.is_empty() && role == Role::Assistant {
            ctx.losses.synthesized(
                "/messages",
                "Anthropic requires the first message to be a user message; a placeholder user turn was inserted before the assistant turn",
                None,
            );
            encoded_messages.push(json!({
                "role": "user",
                "content": [{"type": "text", "text": " "}]
            }));
        }
        let role_fallback = format!("/messages/{first_index}");
        let role_path = messages[first_index]
            .source_path_or(&role_fallback)
            .to_owned();
        if role == Role::Assistant
            && is_last
            && ctx.from != crate::Format::AnthropicMessages
            && !prewarm
        {
            ctx.losses.approximated(
                &role_path,
                "the source protocol treats a trailing assistant message as history; Anthropic interprets it as a response prefill",
                None,
            );
        }
        let mut value = Map::new();
        value.insert(
            "role".into(),
            Value::String(
                match role {
                    Role::Assistant => "assistant",
                    Role::System => "system",
                    Role::Developer => {
                        ctx.losses.approximated(
                            join_path(&role_path, "role"),
                            "OpenAI developer role mapped to the Anthropic system role",
                            None,
                        );
                        "system"
                    }
                    Role::User => "user",
                }
                .into(),
            ),
        );
        value.insert("content".into(), Value::Array(content));
        encoded_messages.push(Value::Object(value));
    }
    if encoded_messages.is_empty() {
        let (placeholder, description) = if prewarm {
            (
                "cache",
                "cache prewarm request has no messages; a non-whitespace placeholder was inserted to keep the request valid",
            )
        } else {
            (
                " ",
                "all messages were dropped; a single-space user message was inserted to keep the request valid",
            )
        };
        ctx.losses.synthesized("/messages", description, None);
        encoded_messages.push(json!({
            "role": "user",
            "content": [{"type": "text", "text": placeholder}]
        }));
    }
    encoded_messages
}

fn encode_cache(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(cache) = &request.cache {
        let cache_path = cache.source_path.clone().unwrap_or_else(|| {
            crate::util::source_path(
                ctx.from,
                "cache_control",
                "prompt_cache_options",
                "prompt_cache_options",
            )
        });
        let breakpoints = {
            let messages = map
                .get("messages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            count_cache_breakpoints(messages, map.get("system"))
        };
        if breakpoints >= 4 {
            ctx.losses.dropped(
                &cache_path,
                "Anthropic allows four cache breakpoints and the request already uses four; the top-level cache breakpoint was dropped",
                None,
            );
        } else {
            map.insert(
                "cache_control".into(),
                encode_cache_control(cache, &cache_path, ctx),
            );
        }
    } else if let Some(options) = &request.prompt_cache_options {
        let explicit_mode = options.mode == Some(crate::ir::PromptCacheMode::Explicit);
        let (breakpoints, last_block_ttl) = {
            let messages = map
                .get("messages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            (
                count_cache_breakpoints(messages, map.get("system")),
                last_block_breakpoint_ttl(messages),
            )
        };
        let automatic_ttl = effective_ttl(options.ttl);
        let skip_automatic = if explicit_mode {
            // OpenAI explicit mode is fully represented by the block-level
            // breakpoints; emitting an automatic one would change the cache
            // boundaries and consume a fifth slot.
            true
        } else if breakpoints >= 4 {
            ctx.losses.approximated(
                "/prompt_cache_options",
                "Anthropic allows four cache breakpoints and the request already uses four; the automatic breakpoint was omitted",
                None,
            );
            true
        } else if let Some(last_ttl) = last_block_ttl {
            // Same-TTL automatic caching is a documented no-op; only a
            // different TTL would make Anthropic reject the request.
            if last_ttl != automatic_ttl {
                ctx.losses.approximated(
                    "/prompt_cache_options",
                    "the last cacheable block has an explicit breakpoint with a different TTL; the automatic breakpoint was omitted to avoid a cache TTL conflict",
                    None,
                );
            }
            true
        } else {
            false
        };
        if !skip_automatic {
            let cache = crate::ir::CacheControl {
                ttl: options.ttl,
                source_path: Some("/prompt_cache_options".into()),
            };
            let cache_path = if options.ttl.is_some() {
                "/prompt_cache_options/ttl"
            } else {
                "/prompt_cache_options"
            };
            map.insert(
                "cache_control".into(),
                encode_cache_control(&cache, cache_path, ctx),
            );
            ctx.losses.approximated(
                "/prompt_cache_options",
                "OpenAI implicit prompt caching mapped to an Anthropic top-level cache_control",
                None,
            );
        }
        if let Some(retention) = request.prompt_cache_retention {
            ctx.losses.approximated(
                "/prompt_cache_retention",
                format!("OpenAI cache retention {retention:?} has no Anthropic equivalent; it was dropped"),
                None,
            );
        }
    } else if let Some(retention) = request.prompt_cache_retention {
        let (breakpoints, last_block_ttl) = {
            let messages = map
                .get("messages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            (
                count_cache_breakpoints(messages, map.get("system")),
                last_block_breakpoint_ttl(messages),
            )
        };
        let automatic_ttl = "5m";
        let skip = if breakpoints >= 4 {
            ctx.losses.approximated(
                "/prompt_cache_retention",
                "Anthropic allows four cache breakpoints and the request already uses four; the retention breakpoint was omitted",
                None,
            );
            true
        } else if let Some(last_ttl) = last_block_ttl {
            if last_ttl != automatic_ttl {
                ctx.losses.approximated(
                    "/prompt_cache_retention",
                    "the last cacheable block has an explicit breakpoint with a different TTL; the retention breakpoint was omitted to avoid a cache TTL conflict",
                    None,
                );
            }
            true
        } else {
            false
        };
        if !skip {
            ctx.losses.approximated(
                "/prompt_cache_retention",
                format!(
                    "OpenAI cache retention {retention:?} mapped to an Anthropic cache breakpoint"
                ),
                None,
            );
            let cache = crate::ir::CacheControl {
                ttl: None,
                source_path: Some("/prompt_cache_retention".into()),
            };
            map.insert(
                "cache_control".into(),
                encode_cache_control(&cache, "/prompt_cache_retention", ctx),
            );
        } else {
            ctx.losses.approximated(
                "/prompt_cache_retention",
                format!("OpenAI cache retention {retention:?} has no Anthropic representation; it was dropped"),
                None,
            );
        }
    }
}

fn encode_metadata(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(user_id) = &request.metadata_user_id {
        let user_id = if user_id.chars().count() > 512 {
            let truncated: String = user_id.chars().take(512).collect();
            ctx.losses.approximated(
                if request.metadata_user_id_path.is_empty() {
                    crate::util::source_path(ctx.from, "metadata/user_id", "user", "user")
                } else {
                    request.metadata_user_id_path.clone()
                },
                "Anthropic metadata.user_id is limited to 512 characters; the value was truncated",
                Some(&Value::String(user_id.clone())),
            );
            truncated
        } else {
            user_id.clone()
        };
        let mut metadata = Map::new();
        metadata.insert("user_id".into(), Value::String(user_id));
        map.insert("metadata".into(), Value::Object(metadata));
    }
    for (key, value) in &request.metadata {
        ctx.losses.dropped(
            crate::util::join_key(
                crate::util::source_path(ctx.from, "metadata", "metadata", "metadata").as_str(),
                key,
            ),
            "Anthropic metadata only supports `user_id`",
            Some(&Value::String(value.clone())),
        );
    }
}

fn encode_unsupported_fields(request: &Request, ctx: &mut Ctx<'_>) {
    if request.store == Some(true) {
        if request.store_source_path.is_empty() && ctx.from == crate::Format::OpenAiResponses {
            // Responses defaults to `store: true` when the field is omitted;
            // the implicit default is synthesized, not a dropped source field.
            ctx.losses.synthesized(
                "/store",
                "Responses defaults `store` to true; Anthropic Messages cannot retain responses server-side",
                None,
            );
        } else {
            let path = if request.store_source_path.is_empty() {
                "/store"
            } else {
                &request.store_source_path
            };
            ctx.losses
                .dropped(path, "Anthropic Messages has no `store` option", None);
        }
    }
    if let Some(moderation) = &request.moderation {
        ctx.losses.dropped(
            "/moderation",
            "Anthropic Messages has no moderation configuration",
            Some(moderation),
        );
    }
    if request.logprobs == Some(true) && ctx.from != crate::Format::OpenAiResponses {
        // Responses requests logprobs through `include`, whose entries are
        // reported individually above; there is no top-level `logprobs` field
        // to point at. Chat Completions does have one.
        ctx.losses
            .dropped("/logprobs", "Anthropic Messages has no logprobs", None);
    }
    if let Some(top_logprobs) = request.top_logprobs.filter(|value| *value > 0) {
        ctx.losses.dropped(
            "/top_logprobs",
            "Anthropic Messages has no top_logprobs",
            Some(&Value::Number(top_logprobs.into())),
        );
    }
    if request
        .verbosity
        .is_some_and(|verbosity| verbosity != crate::ir::Verbosity::Medium)
    {
        ctx.losses.dropped(
            crate::util::source_path(ctx.from, "verbosity", "verbosity", "text/verbosity"),
            "Anthropic Messages has no verbosity control",
            None,
        );
    }
    if request.safety_identifier.is_some() {
        ctx.losses.dropped(
            "/safety_identifier",
            "Anthropic Messages has no safety identifier",
            None,
        );
    }
    if request.prompt_cache_key.is_some() {
        ctx.losses.dropped(
            "/prompt_cache_key",
            "Anthropic Messages has no prompt cache key",
            None,
        );
    }
    if request.include_obfuscation == Some(true) {
        ctx.losses.dropped(
            "/stream_options/include_obfuscation",
            "Anthropic streaming has no obfuscation option",
            None,
        );
    }
}

pub(crate) fn encode(request: &Request, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let mut messages = normalize_tool_pairing(&request.messages, ctx);
    let mut system_blocks = request.system.clone();
    // OpenAI implicit mode adds one automatic breakpoint on top of the latest
    // three explicit ones; leave room for it when the source relies on it.
    let reserve = usize::from(
        request.cache.is_none()
            && request
                .prompt_cache_options
                .as_ref()
                .is_some_and(|options| options.mode != Some(crate::ir::PromptCacheMode::Explicit)),
    );
    enforce_cache_breakpoint_limit(&mut system_blocks, &mut messages, reserve, ctx);
    normalize_mid_system_messages(&mut messages, ctx);
    normalize_prefill_whitespace(&mut messages, ctx);
    normalize_cache_ttl_order(&mut system_blocks, &mut messages, request, ctx);
    let mut map = Map::new();
    map.insert("model".into(), Value::String(request.model.clone()));
    map.insert("max_tokens".into(), encode_max_tokens(request, ctx));

    let (system, leading_instructions) = encode_system_prompt(&system_blocks, &messages, ctx);
    if !system.is_empty() {
        map.insert("system".into(), Value::Array(system));
    }

    let encoded_messages = encode_messages(&messages, leading_instructions, request.prewarm, ctx);
    map.insert("messages".into(), Value::Array(encoded_messages));

    if request.stream {
        if request.prewarm {
            ctx.losses.dropped(
                "/stream",
                "Anthropic cache prewarm requests cannot stream; the stream flag was dropped",
                None,
            );
        } else {
            map.insert("stream".into(), Value::Bool(true));
        }
    }
    // Anthropic API version 2026-10-21 removed sampling parameters entirely.
    // Explicit documented defaults (`temperature`/`top_p` of 1.0) sample the
    // same way as omitted fields, so they are not losses.
    for field in ["temperature", "top_p", "top_k"] {
        let source = crate::util::source_path(ctx.from, field, field, field);
        let present = match field {
            "temperature" => request
                .temperature
                .as_ref()
                .is_some_and(|value| value.as_f64() != Some(1.0)),
            "top_p" => request
                .top_p
                .as_ref()
                .is_some_and(|value| value.as_f64() != Some(1.0)),
            _ => request.top_k.is_some(),
        };
        if present {
            ctx.losses.dropped(
                source,
                format!("Anthropic Messages no longer accepts `{field}`; the value was dropped"),
                None,
            );
        }
    }
    if !request.stop_sequences.is_empty() {
        map.insert(
            "stop_sequences".into(),
            Value::Array(
                request
                    .stop_sequences
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }

    encode_tools(request, &mut map, ctx);

    encode_thinking(request, &mut map, ctx);

    encode_metadata(request, &mut map, ctx);
    encode_unsupported_fields(request, ctx);
    if let Some(tier) = request.service_tier {
        map.insert(
            "service_tier".into(),
            Value::String(service_tier_to_anthropic_request(tier, "/service_tier", ctx).into()),
        );
    }
    if let Some(speed) = request.speed {
        let value = match speed {
            crate::ir::Speed::Standard => "standard",
            crate::ir::Speed::Fast => "fast",
        };
        map.insert("speed".into(), Value::String(value.into()));
    }
    encode_cache(request, &mut map, ctx);

    for (index, entry) in request.include.iter().enumerate() {
        ctx.losses.dropped(
            format!("/include/{index}"),
            format!("Responses include entry `{entry}` has no Anthropic Messages representation"),
            Some(&Value::String(entry.clone())),
        );
    }

    if request.prewarm
        && let Some(cache) = map.remove("cache_control")
    {
        // A top-level breakpoint would cache up to the placeholder message;
        // move it onto the last shared system/tool block instead.
        let mut applied = false;
        if let Some(block) = map
            .get_mut("system")
            .and_then(Value::as_array_mut)
            .and_then(|blocks| blocks.last_mut())
            .and_then(Value::as_object_mut)
        {
            block.insert("cache_control".into(), cache.clone());
            applied = true;
        } else if let Some(tool) = map
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .and_then(|tools| tools.last_mut())
            .and_then(Value::as_object_mut)
        {
            tool.insert("cache_control".into(), cache.clone());
            applied = true;
        }
        if !applied {
            map.insert("cache_control".into(), cache);
        }
    }

    if let Some(comparison) = &request.cache_comparison {
        map.insert(
            "diagnostics".into(),
            json!({
                "previous_message_id": comparison
                    .response_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null)
            }),
        );
    }

    Ok(Value::Object(map))
}

fn count_cache_breakpoints(messages: &[Value], system: Option<&Value>) -> usize {
    let mut count = system
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("cache_control").is_some())
                .count()
        })
        .unwrap_or(0);
    for message in messages {
        if let Some(parts) = message.get("content").and_then(Value::as_array) {
            count += parts
                .iter()
                .filter(|part| part.get("cache_control").is_some())
                .count();
        }
    }
    count
}

/// Effective Anthropic TTL after mapping an OpenAI cache TTL.
fn effective_ttl(ttl: Option<crate::ir::CacheTtl>) -> &'static str {
    match ttl {
        Some(crate::ir::CacheTtl::OneHour)
        | Some(crate::ir::CacheTtl::ThirtyMinutes)
        | Some(crate::ir::CacheTtl::TwelveHours) => "1h",
        Some(crate::ir::CacheTtl::FiveMinutes) | None => "5m",
    }
}

/// TTL of the last cacheable content block's explicit breakpoint, if any.
fn last_block_breakpoint_ttl(messages: &[Value]) -> Option<&'static str> {
    for message in messages.iter().rev() {
        let Some(parts) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts.iter().rev() {
            let kind = part.get("type").and_then(Value::as_str).unwrap_or_default();
            if matches!(
                kind,
                "text" | "image" | "document" | "tool_use" | "tool_result"
            ) {
                return part.get("cache_control").map(|control| {
                    if control.get("ttl").and_then(Value::as_str) == Some("1h") {
                        "1h"
                    } else {
                        "5m"
                    }
                });
            }
        }
    }
    None
}

/// Enforce Anthropic's four-breakpoint limit by dropping the earliest
/// block-level breakpoints; OpenAI writes only the latest ones, so this
/// preserves the effective cached prefixes. `reserve` leaves room for a
/// synthesized automatic breakpoint.
fn enforce_cache_breakpoint_limit(
    system: &mut [TextBlock],
    messages: &mut [Message],
    reserve: usize,
    ctx: &mut Ctx<'_>,
) {
    #[derive(Clone, Copy)]
    enum Slot {
        System(usize),
        Block(usize, usize),
    }

    let mut slots = Vec::new();
    for (index, text) in system.iter().enumerate() {
        if text.cache_control.is_some() {
            slots.push(Slot::System(index));
        }
    }
    for (message_index, message) in messages.iter().enumerate() {
        for (part_index, block) in message.content.iter().enumerate() {
            if block_cache_control(block).is_some() {
                slots.push(Slot::Block(message_index, part_index));
            }
        }
    }

    let limit = 4usize.saturating_sub(reserve);
    let excess = slots.len().saturating_sub(limit);
    for slot in slots.into_iter().take(excess) {
        match slot {
            Slot::System(index) => {
                let path = system[index]
                    .cache_control
                    .as_ref()
                    .and_then(|cache| cache.source_path.clone())
                    .unwrap_or_else(|| format!("/system/{index}/cache_control"));
                system[index].cache_control = None;
                ctx.losses.dropped(
                    path,
                    "Anthropic allows four cache breakpoints; the earliest breakpoint was dropped to preserve the latest writes",
                    None,
                );
            }
            Slot::Block(message_index, part_index) => {
                let block = &mut messages[message_index].content[part_index];
                let path = block_cache_control(block)
                    .and_then(|cache| cache.source_path.clone())
                    .unwrap_or_else(|| format!("/messages/{message_index}/content/{part_index}"));
                take_block_cache_control(block);
                ctx.losses.dropped(
                    path,
                    "Anthropic allows four cache breakpoints; the earliest breakpoint was dropped to preserve the latest writes",
                    None,
                );
            }
        }
    }
}

fn block_cache_control(block: &Block) -> Option<&crate::ir::CacheControl> {
    match block {
        Block::Text(text) => text.cache_control.as_ref(),
        Block::Image(image) => image.cache_control.as_ref(),
        Block::Document(document) => document.cache_control.as_ref(),
        Block::ToolUse(tool) => tool.cache_control.as_ref(),
        Block::ToolResult(result) => result.cache_control.as_ref(),
        _ => None,
    }
}

fn block_cache_control_mut(block: &mut Block) -> Option<&mut crate::ir::CacheControl> {
    match block {
        Block::Text(text) => text.cache_control.as_mut(),
        Block::Image(image) => image.cache_control.as_mut(),
        Block::Document(document) => document.cache_control.as_mut(),
        Block::ToolUse(tool) => tool.cache_control.as_mut(),
        Block::ToolResult(result) => result.cache_control.as_mut(),
        _ => None,
    }
}

fn take_block_cache_control(block: &mut Block) {
    match block {
        Block::Text(text) => text.cache_control = None,
        Block::Image(image) => image.cache_control = None,
        Block::Document(document) => document.cache_control = None,
        Block::ToolUse(tool) => tool.cache_control = None,
        Block::ToolResult(result) => result.cache_control = None,
        _ => {}
    }
}

#[derive(Clone, Copy)]
enum CacheSlot {
    System(usize),
    Message(usize, usize),
}

/// Convert invalid mid-conversation system-message placements into user
/// messages so the target request stays valid, reporting the role change.
fn normalize_mid_system_messages(messages: &mut [Message], ctx: &mut Ctx<'_>) {
    let leading = messages
        .iter()
        .take_while(|message| matches!(message.role, Role::Developer | Role::System))
        .count();
    let mut index = leading;
    while index < messages.len() {
        if !matches!(messages[index].role, Role::Developer | Role::System) {
            index += 1;
            continue;
        }
        let start = index;
        while index < messages.len()
            && matches!(messages[index].role, Role::Developer | Role::System)
        {
            index += 1;
        }
        let end = index;
        let previous_is_user = start > 0 && messages[start - 1].role == Role::User;
        let next_is_assistant = end == messages.len() || messages[end].role == Role::Assistant;
        if previous_is_user && next_is_assistant {
            continue;
        }
        for (offset, message) in messages[start..end].iter_mut().enumerate() {
            let position = start + offset;
            let fallback = format!("/messages/{position}");
            let path = message.source_path_or(&fallback).to_owned();
            message.role = Role::User;
            ctx.losses.approximated(
                join_path(&path, "role"),
                "mid-conversation system message cannot keep its role at this position in Anthropic Messages; it was emitted as a user message",
                None,
            );
        }
    }
}

/// Anthropic rejects assistant prefills that end in whitespace.
fn normalize_prefill_whitespace(messages: &mut Vec<Message>, ctx: &mut Ctx<'_>) {
    let only_message = messages.len() == 1;
    let Some(last) = messages.last_mut() else {
        return;
    };
    if last.role != Role::Assistant {
        return;
    }
    let message_path = last.source_path_or("/messages").to_owned();
    if last.content.is_empty() {
        if only_message {
            last.content.push(Block::Text(TextBlock {
                text: ".".into(),
                source_path: message_path.clone(),
                ..TextBlock::default()
            }));
            ctx.losses.synthesized(
                message_path,
                "the only message is an empty assistant turn; a non-whitespace prefill placeholder was inserted to keep the request valid",
                None,
            );
        } else {
            ctx.losses.dropped(
                message_path,
                "Anthropic prefills cannot be empty; the trailing assistant message was dropped",
                None,
            );
            messages.pop();
        }
        return;
    }
    let mut removed_whitespace_only = false;
    while let Some(Block::Text(text)) = last.content.last_mut() {
        if !text.text.is_empty() && !text.text.ends_with(char::is_whitespace) {
            break;
        }
        let path = text.source_path_or("/messages").to_owned();
        let empty = text.text.is_empty();
        let trimmed = text.text.trim_end().to_owned();
        if trimmed.is_empty() {
            last.content.pop();
            if empty {
                ctx.losses.invalid(
                    &path,
                    "empty text blocks are not valid Anthropic request content; the trailing empty block was removed",
                    None,
                );
            } else {
                ctx.losses.approximated(
                    &path,
                    "Anthropic prefills cannot end with whitespace; the whitespace-only block was removed",
                    None,
                );
            }
            removed_whitespace_only = true;
            continue;
        }
        ctx.losses.approximated(
            path,
            "Anthropic prefills cannot end with whitespace; the trailing whitespace was trimmed",
            None,
        );
        text.text = trimmed;
        return;
    }
    if last.content.is_empty() && removed_whitespace_only {
        if only_message {
            last.content.push(Block::Text(TextBlock {
                text: ".".into(),
                source_path: message_path.clone(),
                ..TextBlock::default()
            }));
            ctx.losses.synthesized(
                message_path,
                "the only message is a whitespace-only assistant turn; a non-whitespace prefill placeholder was inserted to keep the request valid",
                None,
            );
        } else {
            ctx.losses.dropped(
                message_path,
                "Anthropic prefills cannot consist only of whitespace; the trailing assistant message was dropped",
                None,
            );
            messages.pop();
        }
    }
}

/// Anthropic requires longer cache TTLs before shorter ones; upgrade earlier
/// 5m breakpoints when a later breakpoint uses 1h. Runs on the IR so losses can
/// point at the source document.
fn normalize_cache_ttl_order(
    system: &mut [TextBlock],
    messages: &mut [Message],
    request: &Request,
    ctx: &mut Ctx<'_>,
) {
    let mut entries: Vec<(CacheSlot, &'static str, String)> = Vec::new();
    for (index, block) in system.iter().enumerate() {
        if let Some(cache) = &block.cache_control {
            entries.push((
                CacheSlot::System(index),
                effective_ttl(cache.ttl),
                cache
                    .source_path
                    .clone()
                    .unwrap_or_else(|| format!("/system/{index}/cache_control")),
            ));
        }
    }
    // Leading OpenAI system/developer messages are folded into the Anthropic
    // system prompt, so their breakpoints come before message breakpoints.
    let leading = messages
        .iter()
        .take_while(|message| matches!(message.role, Role::Developer | Role::System))
        .count();
    for (message_index, message) in messages.iter().enumerate() {
        let folded = message_index < leading;
        for (part_index, block) in message.content.iter().enumerate() {
            let cache = if folded {
                match block {
                    Block::Text(text) => text.cache_control.as_ref(),
                    // Only text blocks are folded into the system prompt.
                    _ => None,
                }
            } else {
                block_cache_control(block)
            };
            if let Some(cache) = cache {
                entries.push((
                    CacheSlot::Message(message_index, part_index),
                    effective_ttl(cache.ttl),
                    cache.source_path.clone().unwrap_or_else(|| {
                        format!("/messages/{message_index}/content/{part_index}/cache_control")
                    }),
                ));
            }
        }
    }

    let block_breakpoints = entries.len();
    let top_level = if let Some(cache) = &request.cache {
        (block_breakpoints < 4).then(|| {
            (
                effective_ttl(cache.ttl),
                cache.source_path.clone().unwrap_or_else(|| {
                    crate::util::source_path(
                        ctx.from,
                        "cache_control",
                        "prompt_cache_options",
                        "prompt_cache_options",
                    )
                }),
            )
        })
    } else if let Some(options) = &request.prompt_cache_options {
        // Mirrors the encoder: explicit mode and a preceding block breakpoint
        // suppress the automatic top-level breakpoint.
        if options.mode == Some(crate::ir::PromptCacheMode::Explicit)
            || block_breakpoints >= 4
            || last_message_cache_ttl(messages).is_some()
        {
            None
        } else {
            Some((
                effective_ttl(options.ttl),
                "/prompt_cache_options".to_owned(),
            ))
        }
    } else {
        // `prompt_cache_retention` always maps to the default 5m TTL, so it
        // cannot force an earlier upgrade.
        None
    };

    let mut pending_5m = Vec::new();
    let mut upgraded = Vec::new();
    for (index, (_, ttl, _)) in entries.iter().enumerate() {
        if *ttl == "1h" {
            upgraded.append(&mut pending_5m);
        } else {
            pending_5m.push(index);
        }
    }
    if top_level.is_some_and(|(ttl, _)| ttl == "1h") {
        upgraded.append(&mut pending_5m);
    }
    for index in upgraded {
        let (slot, _, path) = &entries[index];
        upgrade_cache_ttl(system, messages, *slot);
        ctx.losses.approximated(
            path,
            "Anthropic requires longer cache TTLs before shorter ones; the 5m breakpoint was upgraded to 1h",
            None,
        );
    }
}

/// TTL of the last cacheable message block's explicit breakpoint, matching the
/// encoder's `last_block_breakpoint_ttl`.
fn last_message_cache_ttl(messages: &[Message]) -> Option<&'static str> {
    for message in messages.iter().rev() {
        for block in message.content.iter().rev() {
            if matches!(
                block,
                Block::Text(_)
                    | Block::Image(_)
                    | Block::Document(_)
                    | Block::ToolUse(_)
                    | Block::ToolResult(_)
            ) {
                return block_cache_control(block).map(|cache| effective_ttl(cache.ttl));
            }
        }
    }
    None
}

fn upgrade_cache_ttl(system: &mut [TextBlock], messages: &mut [Message], slot: CacheSlot) {
    let cache = match slot {
        CacheSlot::System(index) => system
            .get_mut(index)
            .and_then(|block| block.cache_control.as_mut()),
        CacheSlot::Message(message, part) => messages
            .get_mut(message)
            .and_then(|message| message.content.get_mut(part))
            .and_then(block_cache_control_mut),
    };
    if let Some(cache) = cache {
        cache.ttl = Some(crate::ir::CacheTtl::OneHour);
    }
}

fn report_message_name(message: &Message, index: usize, ctx: &mut Ctx<'_>) {
    if message.name.is_some() {
        let fallback = format!("/messages/{index}");
        ctx.losses.dropped(
            join_path(message.source_path_or(&fallback), "name"),
            "Anthropic messages have no per-message name field",
            None,
        );
    }
}

fn append_message_blocks(
    message: &Message,
    path: &str,
    context: BlockContext,
    output: &mut Vec<Value>,
    ctx: &mut Ctx<'_>,
) {
    let message_path = message.source_path_or(path);
    for (index, block) in message.content.iter().enumerate() {
        let fallback = join_path(&join_path(message_path, "content"), &index.to_string());
        let block_path = block.source_path_or(&fallback);
        if let Some(value) = encode_block(block, block_path, context, ctx) {
            output.push(value);
        }
    }
}

/// Normalize tool-call/tool-result ordering into Anthropic's contract: every
/// `tool_result` follows the assistant turn that issued the `tool_use`, every
/// `tool_use` is answered, and results come first in the merged user message.
fn normalize_tool_pairing(messages: &[Message], ctx: &mut Ctx<'_>) -> Vec<Message> {
    let mut output = Vec::with_capacity(messages.len());
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut seen_tool_ids = std::collections::HashSet::new();
    let mut index = 0;

    while index < messages.len() {
        if messages[index].role == Role::User {
            let start = index;
            while index < messages.len() && messages[index].role == Role::User {
                index += 1;
            }
            let mut group = messages[start..index].to_vec();
            let mut results = Vec::new();
            let mut seen_non_result = false;
            let mut reorder_path = None;
            for message in &mut group {
                let mut kept = Vec::new();
                for block in std::mem::take(&mut message.content) {
                    match block {
                        Block::ToolResult(result) => {
                            if seen_non_result && reorder_path.is_none() {
                                reorder_path = Some(result.source_path.clone());
                            }
                            results.push(result);
                        }
                        other => {
                            seen_non_result = true;
                            kept.push(other);
                        }
                    }
                }
                message.content = kept;
            }
            if let Some(path) = reorder_path {
                ctx.losses.reordered(
                    &path,
                    "tool_result blocks were moved to the front of the user message as Anthropic requires",
                );
            }

            let pending_ids: std::collections::HashSet<&str> =
                pending.iter().map(|(id, _)| id.as_str()).collect();
            let mut matched = std::collections::HashSet::new();
            let mut ordered_results = Vec::new();
            let mut result_positions = std::collections::HashMap::new();
            for result in results {
                let tool_use_id = result.tool_use_id.clone();
                let result_is_error = result.is_error == Some(true);
                if !pending_ids.contains(tool_use_id.as_str())
                    && !ctx.dropped_tool_ids.contains(&tool_use_id)
                {
                    ctx.losses.dropped(
                        &result.source_path,
                        format!(
                            "tool_result `{tool_use_id}` does not answer a tool_use in the immediately preceding assistant message; the tool_result was dropped"
                        ),
                        Some(&Value::String(tool_use_id)),
                    );
                    continue;
                }
                matched.insert(tool_use_id.clone());
                if let Some(position) = result_positions.get(&tool_use_id).copied() {
                    let source_path = result.source_path.clone();
                    let existing_error = matches!(
                        ordered_results.get(position),
                        Some(Block::ToolResult(existing)) if existing.is_error == Some(true)
                    );
                    ctx.losses.approximated(
                        &source_path,
                        format!(
                            "multiple tool_result blocks target `{tool_use_id}`; their content was merged because Anthropic requires exactly one result per tool_use"
                        ),
                        Some(&Value::String(tool_use_id.clone())),
                    );
                    if result_is_error && !existing_error {
                        ctx.losses.approximated(
                            &source_path,
                            "the merged tool_result was marked as an error because at least one duplicate result reported an error",
                            None,
                        );
                    }
                    if result.cache_control.is_some() {
                        ctx.losses.dropped(
                            &source_path,
                            "a duplicate tool_result cache breakpoint was dropped; the merged block keeps the first breakpoint",
                            None,
                        );
                    }
                    if result.toolset_name.is_some() {
                        ctx.losses.dropped(
                            &source_path,
                            "a duplicate tool_result toolset name was dropped; the merged block keeps the first name",
                            None,
                        );
                    }
                    if let Some(Block::ToolResult(existing)) = ordered_results.get_mut(position) {
                        existing.content.extend(result.content);
                        if result_is_error {
                            existing.is_error = Some(true);
                        }
                    }
                } else {
                    result_positions.insert(tool_use_id, ordered_results.len());
                    ordered_results.push(Block::ToolResult(result));
                }
            }
            for (id, source_path) in &pending {
                if matched.contains(id) {
                    continue;
                }
                ctx.losses.synthesized(
                    source_path,
                    format!(
                        "tool_use `{id}` has no matching tool_result; an is_error tool_result was synthesized to keep the Anthropic request valid"
                    ),
                    Some(&Value::String(id.clone())),
                );
                ordered_results.push(Block::ToolResult(ToolResultBlock {
                    tool_use_id: id.clone(),
                    content: Vec::new(),
                    is_error: Some(true),
                    cache_control: None,
                    toolset_name: None,
                    source_path: source_path.clone(),
                }));
            }
            pending.clear();
            if !ordered_results.is_empty()
                && let Some(first) = group.first_mut()
            {
                let mut content = ordered_results;
                content.append(&mut first.content);
                first.content = content;
            }
            output.extend(group);
            continue;
        }

        // Any non-user message after an assistant tool_use needs a synthetic
        // user turn with error results before it.
        if !pending.is_empty() {
            let mut content = Vec::new();
            for (id, source_path) in pending.drain(..) {
                ctx.losses.synthesized(
                    &source_path,
                    format!(
                        "tool_use `{id}` has no matching tool_result; an is_error tool_result was synthesized to keep the Anthropic request valid"
                    ),
                    Some(&Value::String(id.clone())),
                );
                content.push(Block::ToolResult(ToolResultBlock {
                    tool_use_id: id,
                    content: Vec::new(),
                    is_error: Some(true),
                    cache_control: None,
                    toolset_name: None,
                    source_path,
                }));
            }
            output.push(Message {
                role: Role::User,
                content,
                name: None,
                source_path: String::new(),
            });
        }

        if messages[index].role == Role::Assistant {
            let mut message = messages[index].clone();
            let mut kept = Vec::with_capacity(message.content.len());
            for block in std::mem::take(&mut message.content) {
                if let Block::ToolUse(tool) = &block {
                    if !seen_tool_ids.insert(tool.id.clone()) {
                        ctx.losses.dropped(
                            &tool.source_path,
                            format!(
                                "duplicate tool_use id `{}`; Anthropic requires unique tool_use ids, so this block was dropped",
                                tool.id
                            ),
                            Some(&Value::String(tool.id.clone())),
                        );
                        continue;
                    }
                    pending.push((tool.id.clone(), tool.source_path.clone()));
                }
                kept.push(block);
            }
            message.content = kept;
            output.push(message);
        } else {
            output.push(messages[index].clone());
        }
        index += 1;
    }

    if !pending.is_empty() {
        let mut content = Vec::new();
        for (id, source_path) in pending {
            ctx.losses.synthesized(
                &source_path,
                format!(
                    "tool_use `{id}` has no matching tool_result; an is_error tool_result was synthesized to keep the Anthropic request valid"
                ),
                Some(&Value::String(id.clone())),
            );
            content.push(Block::ToolResult(ToolResultBlock {
                tool_use_id: id,
                content: Vec::new(),
                is_error: Some(true),
                cache_control: None,
                toolset_name: None,
                source_path,
            }));
        }
        output.push(Message {
            role: Role::User,
            content,
            name: None,
            source_path: String::new(),
        });
    }

    output
}

fn anthropic_allowed_callers(
    callers: &[String],
    code_execution_type: Option<&str>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Vec<String> {
    let mut mapped = Vec::new();
    for (index, caller) in callers.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        match caller.as_str() {
            "direct" => mapped.push("direct".into()),
            "programmatic" => match code_execution_type {
                Some(kind) => {
                    ctx.losses.approximated(
                        &item_path,
                        format!(
                            "Responses `programmatic` caller mapped to the Anthropic `{kind}` caller"
                        ),
                        None,
                    );
                    if !mapped.iter().any(|value| value == kind) {
                        mapped.push(kind.to_owned());
                    }
                }
                None => ctx.losses.dropped(
                    &item_path,
                    "Anthropic `allowed_callers` can only name `code_execution_*` tools; no code execution tool is present, so `programmatic` was dropped",
                    Some(&Value::String("programmatic".into())),
                ),
            },
            other if other.starts_with("code_execution") => {
                if !mapped.iter().any(|value| value == other) {
                    mapped.push(other.to_owned());
                }
            }
            other => ctx.losses.dropped(
                &item_path,
                format!("Anthropic tool `allowed_callers` has no `{other}` value"),
                Some(&Value::String(other.to_owned())),
            ),
        }
    }
    mapped
}

fn encode_tool(tool: &Tool, fallback_path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    let path = tool.source_path_or(fallback_path);
    match &tool.kind {
        ToolKind::Function => {
            let mut map = Map::new();
            let name_path = crate::util::tool_name_source_path(ctx.from, path, false);
            map.insert(
                "name".into(),
                Value::String(crate::util::sanitize_anthropic_name(
                    &tool.name, 128, &name_path, ctx,
                )),
            );
            if let Some(description) = &tool.description {
                map.insert("description".into(), Value::String(description.clone()));
            }
            let schema_path = crate::util::tool_parameters_source_path(ctx.from, path);
            let input_schema = match &tool.input_schema {
                Value::Object(schema)
                    if schema.get("type").and_then(Value::as_str) == Some("object") =>
                {
                    tool.input_schema.clone()
                }
                Value::Object(schema) if !schema.contains_key("type") => {
                    ctx.losses.synthesized(
                        join_path(&schema_path, "type"),
                        "Anthropic tool input schemas require a top-level `type: object`; it was synthesized",
                        None,
                    );
                    let mut schema = schema.clone();
                    schema.insert("type".into(), Value::String("object".into()));
                    Value::Object(schema)
                }
                _ => {
                    ctx.losses.invalid(
                        &schema_path,
                        "Anthropic tool input schemas must have a top-level `type: object`; the schema was replaced with an empty object schema",
                        Some(&tool.input_schema),
                    );
                    json!({"type": "object"})
                }
            };
            map.insert("input_schema".into(), input_schema);
            if let Some(strict) = tool.strict {
                map.insert("strict".into(), Value::Bool(strict));
            } else if ctx.from == crate::Format::OpenAiResponses {
                ctx.losses.approximated(
                    path,
                    "Responses automatic strict-mode selection has no Anthropic equivalent; the tool defaults to non-strict",
                    None,
                );
            }
            if let Some(cache) = &tool.cache_control {
                map.insert(
                    "cache_control".into(),
                    encode_cache_control(
                        cache,
                        &join_path(
                            path,
                            crate::util::source_field(
                                ctx.from,
                                "cache_control",
                                "prompt_cache_breakpoint",
                                "prompt_cache_breakpoint",
                            ),
                        ),
                        ctx,
                    ),
                );
            }
            if let Some(defer_loading) = tool.defer_loading {
                map.insert("defer_loading".into(), Value::Bool(defer_loading));
            }
            if let Some(callers) = &tool.allowed_callers {
                map.insert("allowed_callers".into(), json!(callers));
            }
            Some(Value::Object(map))
        }
        ToolKind::Custom => {
            ctx.losses.approximated(
                path,
                "OpenAI custom tool mapped to an Anthropic function tool with a single string `input` field",
                None,
            );
            if let Some(format) = &tool.custom_format {
                let format_path = match ctx.from {
                    crate::Format::OpenAiChatCompletions => {
                        join_path(&join_path(path, "custom"), "format")
                    }
                    crate::Format::OpenAiResponses => join_path(path, "format"),
                    crate::Format::AnthropicMessages => join_path(path, "format"),
                };
                ctx.losses.dropped(
                    format_path,
                    "Anthropic tools have no custom input format",
                    Some(format),
                );
            }
            let mut map = Map::new();
            let name_path = crate::util::tool_name_source_path(ctx.from, path, true);
            map.insert(
                "name".into(),
                Value::String(crate::util::sanitize_anthropic_name(
                    &tool.name, 128, &name_path, ctx,
                )),
            );
            if let Some(description) = &tool.description {
                map.insert("description".into(), Value::String(description.clone()));
            }
            map.insert(
                "input_schema".into(),
                json!({
                    "type": "object",
                    "properties": {"input": {"type": "string"}},
                    "required": ["input"]
                }),
            );
            if let Some(defer_loading) = tool.defer_loading {
                map.insert("defer_loading".into(), Value::Bool(defer_loading));
            }
            if let Some(callers) = &tool.allowed_callers {
                map.insert("allowed_callers".into(), json!(callers));
            }
            Some(Value::Object(map))
        }
        ToolKind::Server(value) => Some(value.clone()),
    }
}

fn encode_tool_choice(
    choice: &ToolChoice,
    parallel_tool_calls: Option<bool>,
    prewarm: bool,
    tool_names: &std::collections::HashMap<String, (String, ToolKind)>,
    choice_path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    let disable_parallel = parallel_tool_calls.map(|parallel| !parallel);
    let mut map = Map::new();
    let mut downgraded = false;
    match choice {
        ToolChoice::None => {
            map.insert("type".into(), Value::String("none".into()));
            // `disable_parallel_tool_use` is meaningless when no tool may be
            // called, so the parallel flag is not a loss here.
            return Some(Value::Object(map));
        }
        ToolChoice::Auto => {
            if tool_names.is_empty() {
                return None;
            }
            map.insert("type".into(), Value::String("auto".into()));
        }
        ToolChoice::Required => {
            if prewarm {
                downgraded = true;
            }
            if tool_names.is_empty() {
                ctx.losses.dropped(
                    choice_path,
                    "Anthropic `any` tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                return None;
            }
            map.insert(
                "type".into(),
                Value::String(if prewarm { "auto" } else { "any" }.into()),
            );
        }
        ToolChoice::AllowedTools { mode, .. } => {
            let forced = *mode == crate::ir::AllowedToolsMode::Required;
            if tool_names.is_empty() {
                ctx.losses.dropped(
                    choice_path,
                    "Anthropic tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                return None;
            }
            if forced && !prewarm {
                ctx.losses.approximated(
                    choice_path,
                    "OpenAI `allowed_tools` subset has no Anthropic equivalent; `any` preserves the forced tool call, but the subset restriction was dropped",
                    None,
                );
                map.insert("type".into(), Value::String("any".into()));
            } else {
                ctx.losses.dropped(
                    choice_path,
                    if forced {
                        "OpenAI `allowed_tools` subset has no Anthropic equivalent; cache prewarm cannot force a tool choice, so `auto` was used"
                    } else {
                        "OpenAI `allowed_tools` subset has no Anthropic equivalent; the model may choose any tool"
                    },
                    None,
                );
                if forced {
                    downgraded = true;
                }
                map.insert("type".into(), Value::String("auto".into()));
            }
        }
        ToolChoice::Hosted { name } => {
            if prewarm {
                downgraded = true;
                if tool_names.is_empty() {
                    return None;
                }
                map.insert("type".into(), Value::String("auto".into()));
            } else {
                match tool_names.get(name) {
                    Some((output_name, ToolKind::Server(_))) => {
                        map.insert("type".into(), Value::String("tool".into()));
                        map.insert("name".into(), Value::String(output_name.clone()));
                    }
                    _ => {
                        ctx.losses.dropped(
                            choice_path,
                            "the referenced hosted tool definition was dropped, so the hosted tool_choice was removed",
                            Some(&Value::String(name.clone())),
                        );
                        return None;
                    }
                }
            }
        }
        ToolChoice::Specific { name } => {
            if prewarm {
                downgraded = true;
                if tool_names.is_empty() {
                    return None;
                }
                map.insert("type".into(), Value::String("auto".into()));
            } else {
                let Some((output_name, kind)) = tool_names.get(name) else {
                    ctx.losses.dropped(
                        choice_path,
                        "the referenced tool definition was dropped, so the named tool_choice was removed",
                        Some(&Value::String(name.clone())),
                    );
                    return None;
                };
                if *kind == ToolKind::Custom {
                    ctx.losses.approximated(
                        choice_path,
                        "OpenAI custom tool choice mapped to a named Anthropic tool",
                        None,
                    );
                }
                if output_name != name {
                    ctx.losses.approximated(
                        crate::util::tool_name_source_path(
                            ctx.from,
                            choice_path,
                            *kind == ToolKind::Custom,
                        ),
                        "tool_choice name was rewritten to match the sanitized Anthropic tool definition",
                        Some(&Value::String(name.clone())),
                    );
                }
                map.insert("type".into(), Value::String("tool".into()));
                map.insert("name".into(), Value::String(output_name.clone()));
            }
        }
    }
    if downgraded {
        ctx.losses.approximated(
            choice_path,
            "Anthropic cache prewarm requests cannot force a tool choice; `auto` was used",
            None,
        );
    }
    if let Some(disable) = disable_parallel {
        map.insert("disable_parallel_tool_use".into(), Value::Bool(disable));
    }
    Some(Value::Object(map))
}

fn encode_web_search_tool(web: &crate::ir::WebSearchTool, ctx: &mut Ctx<'_>) -> Value {
    let mut tool = Map::new();
    tool.insert("type".into(), Value::String("web_search_20250305".into()));
    tool.insert("name".into(), Value::String("web_search".into()));
    let value = &web.value;
    if let Some(filters) = value.get("filters").and_then(Value::as_object) {
        if let Some(allowed) = filters
            .get("allowed_domains")
            .filter(|value| !value.is_null())
        {
            tool.insert("allowed_domains".into(), allowed.clone());
        }
        for (key, value) in filters {
            if key != "allowed_domains" && !value.is_null() {
                ctx.losses.dropped(
                    join_path(&join_path(&web.source_path, "filters"), key),
                    format!("Anthropic web search has no `filters.{key}` field"),
                    Some(value),
                );
            }
        }
    }
    if let Some(location) = value.get("user_location").filter(|value| !value.is_null()) {
        match location.as_object() {
            Some(location) => {
                let mut encoded = location.clone();
                match encoded.get("type") {
                    Some(Value::String(kind)) if kind == "approximate" => {}
                    Some(Value::String(kind)) => {
                        ctx.losses.invalid(
                            join_path(
                                &join_path(&web.source_path, "user_location"),
                                "type",
                            ),
                            format!(
                                "Anthropic web search user_location type must be `approximate`; `{kind}` was replaced"
                            ),
                            Some(&Value::String(kind.clone())),
                        );
                        encoded.insert("type".into(), Value::String("approximate".into()));
                    }
                    Some(Value::Null) | None => {
                        // Responses defaults the location type to `approximate`
                        // when omitted or null, but Anthropic requires it
                        // explicitly.
                        encoded.insert("type".into(), Value::String("approximate".into()));
                    }
                    Some(other) => {
                        ctx.losses.invalid(
                            join_path(
                                &join_path(&web.source_path, "user_location"),
                                "type",
                            ),
                            "Anthropic web search user_location type must be `approximate`; the non-string value was replaced",
                            Some(other),
                        );
                        encoded.insert("type".into(), Value::String("approximate".into()));
                    }
                }
                if normalize_anthropic_user_location(
                    &mut encoded,
                    &join_path(&web.source_path, "user_location"),
                    ctx,
                ) {
                    tool.insert("user_location".into(), Value::Object(encoded));
                }
            }
            None => ctx.losses.invalid(
                join_path(&web.source_path, "user_location"),
                "`user_location` must be an object; it was dropped",
                Some(location),
            ),
        }
    } else if ctx.from == crate::Format::OpenAiResponses {
        // Responses defaults an omitted location to the United States;
        // Anthropic has no documented fallback, so the default is materialized.
        let synthesized = json!({"type": "approximate", "country": "US"});
        ctx.losses.synthesized(
            join_path(&web.source_path, "user_location"),
            "OpenAI Responses defaults the web-search user location to the United States; the default was materialized",
            Some(&synthesized),
        );
        tool.insert("user_location".into(), synthesized);
    }
    for field in [
        "search_context_size",
        "external_web_access",
        "search_content_types",
    ] {
        if let Some(value) = value.get(field).filter(|value| !value.is_null()) {
            if field == "search_context_size" && value.as_str() == Some("medium") {
                // OpenAI documents `medium` as the default; the target default
                // behavior is equivalent, so the explicit default loses nothing.
                continue;
            }
            if field == "external_web_access" {
                if value == &Value::Bool(true) {
                    // Live internet access is the target default; the explicitly
                    // specified OpenAI default loses nothing.
                    continue;
                }
                ctx.losses.dropped(
                    join_path(&web.source_path, field),
                    "Anthropic web search cannot disable live internet access; the source requested offline/cache-only search",
                    Some(value),
                );
                continue;
            }
            ctx.losses.dropped(
                join_path(&web.source_path, field),
                format!("Anthropic web search has no `{field}` field"),
                Some(value),
            );
        }
    }
    for (key, value) in value.as_object().into_iter().flatten() {
        if !matches!(
            key.as_str(),
            "type"
                | "filters"
                | "user_location"
                | "search_context_size"
                | "external_web_access"
                | "search_content_types"
                | "name"
        ) && !value.is_null()
        {
            ctx.losses.dropped(
                join_path(&web.source_path, key),
                format!("Anthropic web search has no `{key}` field"),
                Some(value),
            );
        }
    }
    Value::Object(tool)
}

fn normalize_anthropic_user_location(
    location: &mut Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> bool {
    let unknown: Vec<String> = location
        .keys()
        .filter(|key| {
            !matches!(
                key.as_str(),
                "type" | "city" | "country" | "region" | "timezone"
            )
        })
        .cloned()
        .collect();
    for key in unknown {
        if let Some(value) = location.remove(&key).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, &key),
                format!("Anthropic web search user_location has no `{key}` field"),
                Some(&value),
            );
        }
    }
    for field in ["city", "region", "timezone"] {
        // Chat Completions nests the location fields under `approximate`,
        // while Responses keeps them flat on `user_location`.
        let field_path = if ctx.from == crate::Format::OpenAiChatCompletions {
            join_path(&join_path(path, "approximate"), field)
        } else {
            join_path(path, field)
        };
        match location.get(field).cloned() {
            None => {}
            Some(Value::Null) => {
                location.remove(field);
            }
            Some(Value::String(text)) if text.is_empty() => {
                location.remove(field);
                ctx.losses.invalid(
                    &field_path,
                    format!(
                        "Anthropic web search user_location `{field}` must not be empty; it was dropped"
                    ),
                    None,
                );
            }
            Some(Value::String(text)) if text.chars().count() > 255 => {
                ctx.losses.approximated(
                    &field_path,
                    format!(
                        "Anthropic web search user_location `{field}` is limited to 255 characters; the value was truncated"
                    ),
                    Some(&Value::String(text.clone())),
                );
                location.insert(
                    field.into(),
                    Value::String(text.chars().take(255).collect()),
                );
            }
            Some(Value::String(_)) => {}
            Some(other) => {
                location.remove(field);
                ctx.losses.invalid(
                    &field_path,
                    format!(
                        "Anthropic web search user_location `{field}` must be a string; it was dropped"
                    ),
                    Some(&other),
                );
            }
        }
    }
    let country_path = if ctx.from == crate::Format::OpenAiChatCompletions {
        join_path(&join_path(path, "approximate"), "country")
    } else {
        join_path(path, "country")
    };
    match location.get("country").cloned() {
        None => {}
        Some(Value::Null) => {
            location.remove("country");
        }
        Some(Value::String(country)) if country.chars().count() == 2 => {}
        Some(other) => {
            location.remove("country");
            ctx.losses.invalid(
                country_path,
                "Anthropic web search user_location `country` must be a two-letter code; it was dropped",
                Some(&other),
            );
        }
    }
    ["city", "country", "region", "timezone"]
        .iter()
        .any(|field| location.get(*field).is_some_and(|value| !value.is_null()))
}

fn encode_tools(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let strict_tools: Vec<&Tool> = request
        .tools
        .iter()
        .filter(|tool| tool.strict == Some(true))
        .collect();
    let optional_properties: usize = strict_tools
        .iter()
        .map(|tool| crate::convert::anthropic_schema_optional_properties(&tool.input_schema))
        .sum();
    let union_properties: usize = strict_tools
        .iter()
        .map(|tool| crate::convert::anthropic_schema_union_properties(&tool.input_schema))
        .sum();
    let strict_limits_exceeded = !strict_tools.is_empty()
        && (strict_tools.len() > 20 || optional_properties > 24 || union_properties > 16);
    if strict_limits_exceeded {
        ctx.losses.approximated(
            "/tools",
            "Anthropic structured-output complexity limits were exceeded; strict mode was disabled for tool definitions",
            None,
        );
    }
    let code_execution_type = request.tools.iter().find_map(|tool| match &tool.kind {
        ToolKind::Server(value) => value
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| kind.starts_with("code_execution"))
            .map(str::to_owned),
        _ => None,
    });
    let mut tool_names = std::collections::HashMap::new();
    let mut emitted_names = std::collections::HashSet::new();
    if !request.tools.is_empty() {
        let mut tools = Vec::new();
        for (index, tool) in request.tools.iter().enumerate() {
            let fallback = format!("/tools/{index}");
            let tool_path = tool.source_path_or(&fallback).to_owned();
            let mut owned = tool.clone();
            if let Some(callers) = &tool.allowed_callers {
                let mapped = anthropic_allowed_callers(
                    callers,
                    code_execution_type.as_deref(),
                    &join_path(&fallback, "allowed_callers"),
                    ctx,
                );
                owned.allowed_callers = (!mapped.is_empty()).then_some(mapped);
            }
            if let Some(mut value) = encode_tool(&owned, &fallback, ctx) {
                let emitted_name = value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if !emitted_name.is_empty() && !emitted_names.insert(emitted_name.clone()) {
                    ctx.losses.dropped(
                        &tool_path,
                        format!(
                            "duplicate tool name `{emitted_name}`; Anthropic requires unique tool names, so this definition was dropped"
                        ),
                        Some(&value),
                    );
                    continue;
                }
                if strict_limits_exceeded
                    && tool.strict == Some(true)
                    && let Some(map) = value.as_object_mut()
                {
                    map.insert("strict".into(), Value::Bool(false));
                }
                if tool.strict == Some(true)
                    && !strict_limits_exceeded
                    && let Some(schema) = value
                        .as_object_mut()
                        .and_then(|map| map.get_mut("input_schema"))
                {
                    let path = crate::util::tool_parameters_source_path(
                        ctx.from,
                        tool.source_path_or(&fallback),
                    );
                    let mut normalized = schema.clone();
                    crate::convert::strip_recursive_refs(&mut normalized, &path, ctx);
                    *schema = crate::convert::anthropic_json_schema(&normalized, &path, ctx);
                }
                if let Some(name) = value.get("name").and_then(Value::as_str) {
                    tool_names.insert(tool.name.clone(), (name.to_owned(), tool.kind.clone()));
                }
                tools.push(value);
            }
        }
        if !tools.is_empty() {
            map.insert("tools".into(), Value::Array(tools));
        }
    }

    if let Some(web) = &request.web_search_tool {
        let duplicate = emitted_names.contains("web_search");
        if duplicate {
            ctx.losses.dropped(
                &web.source_path,
                "hosted web-search tool was dropped because a client tool named `web_search` is also present; Anthropic tool names must be unique",
                Some(&web.value),
            );
        } else {
            let value = encode_web_search_tool(web, ctx);
            emitted_names.insert("web_search".into());
            tool_names.insert(
                "web_search".into(),
                ("web_search".into(), ToolKind::Server(value.clone())),
            );
            match map.get_mut("tools").and_then(Value::as_array_mut) {
                Some(tools) => tools.push(value),
                None => {
                    map.insert("tools".into(), Value::Array(vec![value]));
                }
            }
        }
    }

    if let Some(choice) = &request.tool_choice {
        if let Some(choice) = encode_tool_choice(
            choice,
            request.parallel_tool_calls,
            request.prewarm,
            &tool_names,
            request.tool_choice_path(),
            ctx,
        ) {
            map.insert("tool_choice".into(), choice);
        }
    } else if request.parallel_tool_calls == Some(false) && !tool_names.is_empty() {
        let mut choice = Map::new();
        choice.insert("type".into(), Value::String("auto".into()));
        choice.insert("disable_parallel_tool_use".into(), Value::Bool(true));
        map.insert("tool_choice".into(), Value::Object(choice));
    }
}

fn encode_thinking_mode(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let Some(mode) = &request.reasoning.mode else {
        return;
    };
    let mut thinking = Map::new();
    match mode {
        ReasoningMode::Disabled => {
            thinking.insert("type".into(), Value::String("disabled".into()));
        }
        ReasoningMode::Adaptive => {
            thinking.insert("type".into(), Value::String("adaptive".into()));
        }
        ReasoningMode::BetweenTools => {
            thinking.insert("type".into(), Value::String("between_tools".into()));
        }
        ReasoningMode::Enabled { budget_tokens } => {
            thinking.insert("type".into(), Value::String("enabled".into()));
            thinking.insert(
                "budget_tokens".into(),
                Value::Number((*budget_tokens).into()),
            );
        }
    }
    if let Some(display) = &request.reasoning.display {
        if matches!(
            mode,
            ReasoningMode::Adaptive | ReasoningMode::Enabled { .. }
        ) && (display == "summarized" || display == "omitted")
        {
            thinking.insert("display".into(), Value::String(display.clone()));
        } else {
            ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "thinking/display",
                    "reasoning_effort",
                    "reasoning/summary",
                ),
                "this thinking mode does not support a display setting",
                None,
            );
        }
    }
    map.insert("thinking".into(), Value::Object(thinking));
}

fn encode_thinking(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    encode_thinking_mode(request, map, ctx);
    let mut output_config = Map::new();
    if let Some(effort) = request.reasoning.effort {
        output_config.insert(
            "effort".into(),
            Value::String(
                effort_to_anthropic(
                    effort,
                    &crate::util::source_path(
                        ctx.from,
                        "output_config/effort",
                        "reasoning_effort",
                        "reasoning/effort",
                    ),
                    ctx,
                )
                .into(),
            ),
        );
    }
    if let Some(format) = &request.output_format {
        // Fields of the JSON schema object in the source document. Chat's
        // `json_object` variant has no `json_schema` member.
        let schema_path = if matches!(format, OutputFormat::JsonObject)
            && ctx.from == crate::Format::OpenAiChatCompletions
        {
            "/response_format".to_owned()
        } else {
            crate::util::source_path(
                ctx.from,
                "output_config/format",
                "response_format/json_schema",
                "text/format",
            )
            .to_owned()
        };
        if request.prefill
            || request
                .messages
                .last()
                .is_some_and(|message| message.role == Role::Assistant)
        {
            ctx.losses.dropped(
                &schema_path,
                "Anthropic structured outputs are incompatible with message prefilling; the format was dropped",
                None,
            );
            if !output_config.is_empty() {
                map.insert("output_config".into(), Value::Object(output_config));
            }
            return;
        }
        if request.prewarm {
            ctx.losses.dropped(
                &schema_path,
                "Anthropic cache prewarm requests cannot use structured outputs; the format was dropped",
                None,
            );
            if !output_config.is_empty() {
                map.insert("output_config".into(), Value::Object(output_config));
            }
            return;
        }
        match format {
            OutputFormat::JsonObject => {
                // Anthropic structured outputs cannot allow arbitrary keys.
                ctx.losses.dropped(
                    crate::util::source_path(
                        ctx.from,
                        "output_config/format",
                        "response_format",
                        "text/format",
                    ),
                    "Anthropic structured outputs cannot represent an arbitrary-key JSON object; the format was dropped",
                    None,
                );
            }
            OutputFormat::JsonSchema {
                name,
                description,
                schema,
                strict,
            } => {
                if name.is_some() {
                    ctx.losses.dropped(
                        join_path(&schema_path, "name"),
                        "Anthropic structured outputs have no schema name",
                        None,
                    );
                }
                if description.is_some() {
                    ctx.losses.dropped(
                        join_path(&schema_path, "description"),
                        "Anthropic structured outputs have no schema description",
                        None,
                    );
                }
                match *strict {
                    Some(true) => {}
                    Some(false) => {
                        ctx.losses.approximated(
                            join_path(&schema_path, "strict"),
                            "Anthropic structured outputs always enforce the schema",
                            None,
                        );
                    }
                    None => {
                        ctx.losses.approximated(
                            schema_path.clone(),
                            "OpenAI response_format omitted `strict` (default false); Anthropic structured outputs always enforce the schema",
                            None,
                        );
                    }
                }
                let mut optional_properties =
                    crate::convert::anthropic_schema_optional_properties(schema);
                let mut union_properties =
                    crate::convert::anthropic_schema_union_properties(schema);
                for tool in request
                    .tools
                    .iter()
                    .filter(|tool| tool.strict == Some(true))
                {
                    optional_properties +=
                        crate::convert::anthropic_schema_optional_properties(&tool.input_schema);
                    union_properties +=
                        crate::convert::anthropic_schema_union_properties(&tool.input_schema);
                }
                if optional_properties > 24 || union_properties > 16 {
                    ctx.losses.approximated(
                        join_path(&schema_path, "schema"),
                        "Anthropic structured-output complexity limits were exceeded; the output format was dropped",
                        None,
                    );
                    if !output_config.is_empty() {
                        map.insert("output_config".into(), Value::Object(output_config));
                    }
                    return;
                }
                let mut format = Map::new();
                format.insert("type".into(), Value::String("json_schema".into()));
                let schema_path = join_path(&schema_path, "schema");
                let mut schema = schema.clone();
                crate::convert::strip_recursive_refs(&mut schema, &schema_path, ctx);
                format.insert(
                    "schema".into(),
                    crate::convert::anthropic_json_schema(&schema, &schema_path, ctx),
                );
                output_config.insert("format".into(), Value::Object(format));
            }
        }
    }
    if !output_config.is_empty() {
        map.insert("output_config".into(), Value::Object(output_config));
    }
}
