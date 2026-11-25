use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{effort_to_str, read_reasoning, service_tier_to_chat},
    ir::{
        AllowedToolsMode, Block, CacheTtl, Effort, Message, OutputFormat, ReasoningMode, Request,
        Role, ServiceTier, TextBlock, ThinkingBlock, Tool, ToolChoice, ToolKind,
    },
    util::{
        Ctx, as_object, as_str, get_array, get_bool, get_f64, get_object, get_string, get_u64,
        join_path, json_number, required_string, type_name,
    },
};

use super::content::{
    decode_assistant_content, decode_legacy_function_call, decode_text_content, decode_tool_calls,
    decode_tool_content, decode_user_content, encode_assistant_blocks, encode_system_content,
    encode_text_part, encode_tool_result_message, encode_user_block,
};
use super::response::parse_service_tier;

const REQUEST_KEYS: &[&str] = &[
    "model",
    "messages",
    "stream",
    "stream_options",
    "store",
    "reasoning_effort",
    "max_completion_tokens",
    "max_tokens",
    "temperature",
    "top_p",
    "stop",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "response_format",
    "metadata",
    "user",
    "safety_identifier",
    "prompt_cache_key",
    "prompt_cache_retention",
    "prompt_cache_options",
    "service_tier",
    "n",
    "logprobs",
    "top_logprobs",
    "logit_bias",
    "frequency_penalty",
    "presence_penalty",
    "seed",
    "prediction",
    "audio",
    "modalities",
    "verbosity",
    "web_search_options",
    "functions",
    "function_call",
    "moderation",
];

const MESSAGE_KEYS: &[&str] = &[
    "role",
    "content",
    "name",
    "tool_calls",
    "tool_call_id",
    "function_call",
    "refusal",
    "audio",
    "reasoning_content",
    "reasoning",
];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Request, Error> {
    let map = as_object(value, "", ctx)?;
    let mut request = Request {
        model: required_string(map, "model", "", ctx)?,
        stream: get_bool(map, "stream", "", ctx)?.unwrap_or(false),
        temperature: get_f64(map, "temperature", "", ctx)?,
        top_p: get_f64(map, "top_p", "", ctx)?,
        ..Request::default()
    };

    let max_completion = get_u64(map, "max_completion_tokens", "", ctx)?;
    let max_tokens = get_u64(map, "max_tokens", "", ctx)?;
    request.max_tokens = max_completion.or(max_tokens);
    if let (Some(completion), Some(legacy)) = (max_completion, max_tokens)
        && completion != legacy
    {
        ctx.losses.dropped(
            "/max_tokens",
            "both `max_completion_tokens` and `max_tokens` were supplied; `max_tokens` was ignored",
            map.get("max_tokens"),
        );
    }
    if let Some(temperature) = request.temperature
        && !(0.0..=2.0).contains(&temperature)
    {
        return Err(ctx.invalid("/temperature", "temperature must be between 0 and 2"));
    }
    if let Some(top_p) = request.top_p
        && !(0.0..=1.0).contains(&top_p)
    {
        return Err(ctx.invalid("/top_p", "top_p must be between 0 and 1"));
    }

    if let Some(stop) = map.get("stop").filter(|value| !value.is_null()) {
        request.stop_sequences = decode_stop(stop, "/stop", ctx)?;
    }

    let messages = get_array(map, "messages", "", ctx)?
        .ok_or_else(|| ctx.invalid("/messages", "missing required field"))?;
    if messages.is_empty() {
        return Err(ctx.invalid("/messages", "at least one message is required"));
    }
    let (system, messages) = decode_messages(messages, ctx)?;
    request.system = system;
    request.messages = messages;

    if let Some(tools) = get_array(map, "tools", "", ctx)? {
        for (index, tool) in tools.iter().enumerate() {
            if let Some(tool) = decode_tool(tool, &format!("/tools/{index}"), ctx)? {
                request.tools.push(tool);
            }
        }
    }

    if let Some(choice) = map.get("tool_choice").filter(|value| !value.is_null()) {
        request.tool_choice = decode_tool_choice(choice, "/tool_choice", ctx)?;
    }
    request.parallel_tool_calls = get_bool(map, "parallel_tool_calls", "", ctx)?;

    if let Some(effort) = get_string(map, "reasoning_effort", "", ctx)? {
        match effort.as_str() {
            "none" => request.reasoning.mode = Some(ReasoningMode::Disabled),
            "minimal" => request.reasoning.effort = Some(Effort::Minimal),
            "low" => request.reasoning.effort = Some(Effort::Low),
            "medium" => request.reasoning.effort = Some(Effort::Medium),
            "high" => request.reasoning.effort = Some(Effort::High),
            "xhigh" => request.reasoning.effort = Some(Effort::Xhigh),
            "max" => request.reasoning.effort = Some(Effort::Max),
            other => ctx.losses.dropped(
                "/reasoning_effort",
                format!("unknown OpenAI reasoning effort `{other}`"),
                map.get("reasoning_effort"),
            ),
        }
    }

    if let Some(format) = map.get("response_format").filter(|value| !value.is_null()) {
        request.output_format = decode_response_format(format, "/response_format", ctx)?;
    }

    decode_identity(map, &mut request, ctx)?;
    decode_cache(map, &mut request, ctx)?;

    if let Some(tier) = get_string(map, "service_tier", "", ctx)? {
        let parsed = parse_service_tier(&tier, "/service_tier", ctx);
        if matches!(
            parsed,
            Some(ServiceTier::Fast) | Some(ServiceTier::Priority)
        ) {
            // OpenAI `fast` and `priority` both opt into Fast mode; Anthropic
            // carries that meaning in the separate top-level `speed` field.
            request.speed = Some(crate::ir::Speed::Fast);
        }
        request.service_tier = parsed;
    }

    if let Some(n) = get_u64(map, "n", "", ctx)? {
        if n == 0 {
            return Err(ctx.invalid("/n", "`n` must be at least 1"));
        }
        if n > 1 {
            ctx.losses.dropped(
                "/n",
                "Anthropic Messages has no multiple-choice parameter; only one choice is produced",
                map.get("n"),
            );
        }
    }

    for field in [
        "logit_bias",
        "seed",
        "prediction",
        "audio",
        "web_search_options",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            if field == "logit_bias" && value.as_object().is_some_and(Map::is_empty) {
                continue;
            }
            ctx.losses.dropped(
                join_path("", field),
                format!("field `{field}` has no representation in Anthropic Messages"),
                Some(value),
            );
        }
    }
    if let Some(modalities) = map.get("modalities").filter(|value| !value.is_null()) {
        let text_only = modalities
            .as_array()
            .is_some_and(|values| values.len() == 1 && values[0] == "text");
        if !text_only {
            ctx.losses.dropped(
                "/modalities",
                "Anthropic Messages only produces text output",
                Some(modalities),
            );
        }
    }
    request.moderation = map
        .get("moderation")
        .filter(|value| !value.is_null())
        .cloned();
    // Chat defaults to no response storage; materialize that default so a
    // Responses target (which defaults to `store: true`) does not silently
    // change retention semantics.
    request.store = Some(get_bool(map, "store", "", ctx)?.unwrap_or(false));
    request.logprobs = get_bool(map, "logprobs", "", ctx)?;
    if let Some(value) = get_u64(map, "top_logprobs", "", ctx)? {
        if value > 20 {
            return Err(ctx.invalid("/top_logprobs", "top_logprobs must be between 0 and 20"));
        }
        if value > 0 && request.logprobs != Some(true) {
            return Err(ctx.invalid("/top_logprobs", "top_logprobs requires logprobs to be true"));
        }
        request.top_logprobs = Some(value);
    }
    request.safety_identifier = get_string(map, "safety_identifier", "", ctx)?;
    request.prompt_cache_key = get_string(map, "prompt_cache_key", "", ctx)?;
    if let Some(verbosity) = get_string(map, "verbosity", "", ctx)? {
        request.verbosity = match verbosity.as_str() {
            "low" => Some(crate::ir::Verbosity::Low),
            "medium" => Some(crate::ir::Verbosity::Medium),
            "high" => Some(crate::ir::Verbosity::High),
            other => {
                ctx.losses.dropped(
                    "/verbosity",
                    format!("unknown OpenAI verbosity `{other}`"),
                    map.get("verbosity"),
                );
                None
            }
        };
    }
    for field in ["frequency_penalty", "presence_penalty"] {
        if let Some(value) = get_f64(map, field, "", ctx)? {
            if !(-2.0..=2.0).contains(&value) {
                return Err(ctx.invalid(
                    &join_path("", field),
                    format!("{field} must be between -2 and 2"),
                ));
            }
            if value != 0.0 {
                ctx.losses.dropped(
                    join_path("", field),
                    format!("field `{field}` has no representation in Anthropic Messages"),
                    map.get(field),
                );
            }
        }
    }
    if let Some(options) = get_object(map, "stream_options", "", ctx)? {
        request.include_obfuscation =
            get_bool(options, "include_obfuscation", "/stream_options", ctx)?;
        ctx.unknown_fields(
            options,
            &["include_usage", "include_obfuscation"],
            "/stream_options",
        );
    }

    if let Some(functions) = get_array(map, "functions", "", ctx)? {
        for (index, function) in functions.iter().enumerate() {
            let path = format!("/functions/{index}");
            request
                .tools
                .push(decode_function(function, &path, &path, ctx)?);
        }
        if !functions.is_empty() {
            ctx.losses.approximated(
                "/functions",
                "legacy OpenAI `functions` converted to Anthropic tools",
                None,
            );
        }
    }

    if let Some(call) = map.get("function_call").filter(|value| !value.is_null()) {
        if request.tool_choice.is_some() {
            ctx.losses.dropped(
                "/function_call",
                "both `tool_choice` and `function_call` were supplied; `function_call` was ignored",
                Some(call),
            );
        } else {
            request.tool_choice = decode_legacy_tool_choice(call, "/function_call", ctx)?;
            ctx.losses.approximated(
                "/function_call",
                "legacy OpenAI `function_call` mapped to an Anthropic tool choice",
                None,
            );
        }
    }

    ctx.unknown_fields_with_thinking(map, REQUEST_KEYS, "");
    Ok(request)
}

fn decode_messages(
    messages: &[Value],
    ctx: &mut Ctx<'_>,
) -> Result<(Vec<TextBlock>, Vec<Message>), Error> {
    let mut system = Vec::new();
    let mut output = Vec::new();
    let mut leading_system = true;
    let mut last_legacy: Option<(String, String)> = None;

    for (index, value) in messages.iter().enumerate() {
        let path = format!("/messages/{index}");
        let map = as_object(value, &path, ctx)?;
        let role = required_string(map, "role", &path, ctx)?;

        match role.as_str() {
            "system" | "developer" => {
                let content = map.get("content").ok_or_else(|| {
                    ctx.invalid(&path, "system/developer message is missing `content`")
                })?;
                let blocks = decode_text_content(content, &join_path(&path, "content"), ctx)?;
                let name = get_string(map, "name", &path, ctx)?;
                if role == "system" && leading_system {
                    if name.is_some() {
                        ctx.losses.dropped(
                            join_path(&path, "name"),
                            "Anthropic top-level system blocks have no per-message name",
                            map.get("name"),
                        );
                    }
                    system.extend(blocks);
                } else {
                    leading_system = false;
                    output.push(Message {
                        role: if role == "developer" {
                            Role::Developer
                        } else {
                            Role::System
                        },
                        content: blocks.into_iter().map(Block::Text).collect(),
                        name,
                        source_path: path.clone(),
                    });
                }
            }
            "user" => {
                leading_system = false;
                let content = map
                    .get("content")
                    .ok_or_else(|| ctx.invalid(&path, "user message is missing `content`"))?;
                let blocks = decode_user_content(content, &join_path(&path, "content"), ctx)?;
                let name = get_string(map, "name", &path, ctx)?;
                output.push(Message {
                    role: Role::User,
                    content: blocks,
                    name,
                    source_path: path.clone(),
                });
            }
            "assistant" => {
                leading_system = false;
                let mut blocks = Vec::new();
                match map.get("content") {
                    None | Some(Value::Null) => {}
                    Some(content) => {
                        blocks.extend(decode_assistant_content(
                            content,
                            &join_path(&path, "content"),
                            ctx,
                        )?);
                    }
                }
                if let Some(refusal) = get_string(map, "refusal", &path, ctx)? {
                    blocks.push(Block::Refusal(crate::ir::RefusalBlock {
                        text: refusal,
                        source_path: join_path(&path, "refusal"),
                    }));
                }
                if let Some(calls) = map.get("tool_calls").filter(|value| !value.is_null()) {
                    blocks.extend(decode_tool_calls(
                        calls,
                        &join_path(&path, "tool_calls"),
                        ctx,
                    )?);
                }
                if let Some(call) = map.get("function_call").filter(|value| !value.is_null()) {
                    let call_map = as_object(call, &join_path(&path, "function_call"), ctx)?;
                    let name =
                        get_string(call_map, "name", &join_path(&path, "function_call"), ctx)?
                            .unwrap_or_default();
                    let id = format!("call_legacy_{index}");
                    let block = decode_legacy_function_call(
                        call,
                        &join_path(&path, "function_call"),
                        id.clone(),
                        ctx,
                    )?;
                    last_legacy = Some((name, id));
                    blocks.push(block);
                }
                if map.get("audio").is_some_and(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(&path, "audio"),
                        "OpenAI assistant audio has no Anthropic representation",
                        map.get("audio"),
                    );
                }
                let options = ctx.options;
                if let Some((reasoning, field)) = read_reasoning(map, options, &path, ctx)
                    && !reasoning.is_empty()
                {
                    blocks.insert(
                        0,
                        Block::Thinking(ThinkingBlock {
                            text: reasoning,
                            signature: None,
                            source_path: join_path(&path, &field),
                        }),
                    );
                }
                let name = get_string(map, "name", &path, ctx)?;
                output.push(Message {
                    role: Role::Assistant,
                    content: blocks,
                    name,
                    source_path: path.clone(),
                });
            }
            "tool" => {
                leading_system = false;
                let tool_use_id = required_string(map, "tool_call_id", &path, ctx)?;
                let content = map
                    .get("content")
                    .ok_or_else(|| ctx.invalid(&path, "tool message is missing `content`"))?;
                if content.is_null() {
                    return Err(ctx.invalid(
                        &join_path(&path, "content"),
                        "tool content must not be null",
                    ));
                }
                let blocks = decode_tool_content(content, &join_path(&path, "content"), ctx)?;
                output.push(Message {
                    role: Role::User,
                    content: vec![Block::ToolResult(crate::ir::ToolResultBlock {
                        tool_use_id,
                        content: blocks,
                        is_error: None,
                        cache_control: None,
                        toolset_name: None,
                        source_path: path.clone(),
                    })],
                    name: None,
                    source_path: path.clone(),
                });
            }
            "function" => {
                leading_system = false;
                let name = required_string(map, "name", &path, ctx)?;
                let content = match map.get("content") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(value) => decode_tool_content(value, &join_path(&path, "content"), ctx)?,
                };
                let (tool_use_id, loss) = match last_legacy
                    .as_ref()
                    .filter(|(legacy_name, _)| legacy_name == &name)
                {
                    Some((_, id)) => (id.clone(), false),
                    None => (format!("call_legacy_{index}"), true),
                };
                if loss {
                    ctx.losses.synthesized(
                        &path,
                        "legacy function result had no matching function_call; a synthetic tool_use_id was used",
                        None,
                    );
                }
                ctx.losses.approximated(
                    &path,
                    "legacy OpenAI function result mapped to an Anthropic tool_result block",
                    None,
                );
                output.push(Message {
                    role: Role::User,
                    content: vec![Block::ToolResult(crate::ir::ToolResultBlock {
                        tool_use_id,
                        content,
                        is_error: None,
                        cache_control: None,
                        toolset_name: None,
                        source_path: path.clone(),
                    })],
                    name: None,
                    source_path: path.clone(),
                });
            }
            other => {
                return Err(ctx.invalid(
                    &join_path(&path, "role"),
                    format!("unknown OpenAI message role `{other}`"),
                ));
            }
        }
        ctx.unknown_fields_with_thinking(map, MESSAGE_KEYS, &path);
    }
    Ok((system, output))
}

fn decode_stop(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Vec<String>, Error> {
    match value {
        Value::String(stop) => Ok(vec![stop.clone()]),
        Value::Array(stops) => {
            if stops.len() > 4 {
                return Err(ctx.invalid(path, "at most 4 stop sequences are allowed"));
            }
            let mut output = Vec::new();
            for (index, stop) in stops.iter().enumerate() {
                output.push(as_str(stop, &join_path(path, &index.to_string()), ctx)?.to_owned());
            }
            Ok(output)
        }
        other => Err(ctx.invalid(
            path,
            format!("expected string or array, found {}", type_name(other)),
        )),
    }
}

fn decode_tool(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Option<Tool>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let tool = match kind.as_str() {
        "function" => {
            let function = map
                .get("function")
                .filter(|value| !value.is_null())
                .ok_or_else(|| ctx.invalid(path, "function tool is missing `function`"))?;
            Some(decode_function(
                function,
                &join_path(path, "function"),
                path,
                ctx,
            )?)
        }
        "custom" => {
            let custom = get_object(map, "custom", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "custom tool is missing `custom`"))?;
            let name = required_string(custom, "name", &join_path(path, "custom"), ctx)?;
            let description = get_string(custom, "description", &join_path(path, "custom"), ctx)?;
            let custom_format = custom
                .get("format")
                .filter(|value| !value.is_null())
                .cloned()
                .map(flatten_custom_format);
            ctx.unknown_fields(
                custom,
                &["name", "description", "format"],
                &join_path(path, "custom"),
            );
            Some(Tool {
                name,
                description,
                input_schema: Value::Object(Map::new()),
                strict: None,
                cache_control: None,
                kind: ToolKind::Custom,
                custom_format,
                source_path: path.to_owned(),
                marker: None,
            })
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown OpenAI tool type `{other}`"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, &["type", "function", "custom"], path);
    Ok(tool)
}

fn decode_function(
    value: &Value,
    path: &str,
    source_path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Tool, Error> {
    let map = as_object(value, path, ctx)?;
    let name = required_string(map, "name", path, ctx)?;
    let description = get_string(map, "description", path, ctx)?;
    let input_schema = match map.get("parameters") {
        None | Some(Value::Null) => {
            ctx.losses.synthesized(
                join_path(path, "parameters"),
                "OpenAI function omitted `parameters`; an Anthropic `{type: object}` schema was synthesized",
                None,
            );
            json!({"type": "object"})
        }
        Some(value) => {
            let schema = as_object(value, &join_path(path, "parameters"), ctx)?;
            if schema.get("type").and_then(Value::as_str) == Some("object") {
                value.clone()
            } else {
                ctx.losses.synthesized(
                    join_path(path, "parameters/type"),
                    "OpenAI function parameters lacked a top-level `type: object`; it was synthesized",
                    None,
                );
                let mut schema = schema.clone();
                schema.insert("type".into(), Value::String("object".into()));
                Value::Object(schema)
            }
        }
    };
    let strict = get_bool(map, "strict", path, ctx)?;
    ctx.unknown_fields(map, &["name", "description", "parameters", "strict"], path);
    Ok(Tool {
        name,
        description,
        input_schema,
        strict,
        cache_control: None,
        kind: ToolKind::Function,
        custom_format: None,
        source_path: source_path.to_owned(),
        marker: None,
    })
}

fn decode_tool_choice(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<ToolChoice>, Error> {
    if let Some(mode) = value.as_str() {
        return Ok(match mode {
            "none" => Some(ToolChoice::None),
            "auto" => Some(ToolChoice::Auto),
            "required" => Some(ToolChoice::Required),
            other => {
                ctx.losses.dropped(
                    path,
                    format!("unknown OpenAI tool choice `{other}`"),
                    Some(value),
                );
                None
            }
        });
    }
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let choice = match kind.as_str() {
        "function" => {
            let function = get_object(map, "function", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "function tool choice is missing `function`"))?;
            let name = required_string(function, "name", &join_path(path, "function"), ctx)?;
            ctx.unknown_fields(function, &["name"], &join_path(path, "function"));
            Some(ToolChoice::Specific { name })
        }
        "custom" => {
            let custom = get_object(map, "custom", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "custom tool choice is missing `custom`"))?;
            let name = required_string(custom, "name", &join_path(path, "custom"), ctx)?;
            ctx.unknown_fields(custom, &["name"], &join_path(path, "custom"));
            Some(ToolChoice::Specific { name })
        }
        "allowed_tools" => {
            let allowed = get_object(map, "allowed_tools", path, ctx)?.ok_or_else(|| {
                ctx.invalid(path, "allowed_tools choice is missing `allowed_tools`")
            })?;
            let mode = match required_string(allowed, "mode", path, ctx)?.as_str() {
                "auto" => AllowedToolsMode::Auto,
                "required" => AllowedToolsMode::Required,
                other => {
                    return Err(ctx.invalid(
                        &join_path(path, "allowed_tools/mode"),
                        format!("unknown allowed_tools mode `{other}`"),
                    ));
                }
            };
            let tools = get_array(allowed, "tools", path, ctx)?
                .ok_or_else(|| ctx.invalid(&join_path(path, "allowed_tools"), "missing `tools`"))?;
            let mut normalized = Vec::with_capacity(tools.len());
            for (index, tool) in tools.iter().enumerate() {
                let tool_path = format!("{}/allowed_tools/tools/{index}", path);
                let tool_map = as_object(tool, &tool_path, ctx)?;
                if tool_map.get("type").and_then(Value::as_str) == Some("function")
                    && let Some(function) = get_object(tool_map, "function", &tool_path, ctx)?
                    && let Some(name) = get_string(function, "name", &tool_path, ctx)?
                {
                    normalized.push(json!({"type": "function", "name": name}));
                } else if tool_map.get("type").and_then(Value::as_str) == Some("custom")
                    && let Some(custom) = get_object(tool_map, "custom", &tool_path, ctx)?
                    && let Some(name) = get_string(custom, "name", &tool_path, ctx)?
                {
                    normalized.push(json!({"type": "custom", "name": name}));
                } else {
                    normalized.push(tool.clone());
                }
            }
            ctx.unknown_fields(
                allowed,
                &["mode", "tools"],
                &join_path(path, "allowed_tools"),
            );
            Some(ToolChoice::AllowedTools {
                mode,
                tools: normalized,
            })
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown OpenAI tool choice type `{other}`"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, &["type", "function", "custom", "allowed_tools"], path);
    Ok(choice)
}

fn decode_legacy_tool_choice(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<ToolChoice>, Error> {
    if let Some(mode) = value.as_str() {
        return Ok(match mode {
            "none" => Some(ToolChoice::None),
            "auto" => Some(ToolChoice::Auto),
            other => {
                ctx.losses.dropped(
                    path,
                    format!("unknown legacy function_call value `{other}`"),
                    Some(value),
                );
                None
            }
        });
    }
    let map = as_object(value, path, ctx)?;
    let name = required_string(map, "name", path, ctx)?;
    ctx.unknown_fields(map, &["name"], path);
    Ok(Some(ToolChoice::Specific { name }))
}

fn decode_response_format(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<OutputFormat>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let format = match kind.as_str() {
        "text" => None,
        "json_object" => Some(OutputFormat::JsonObject),
        "json_schema" => {
            let schema = get_object(map, "json_schema", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "json_schema format is missing `json_schema`"))?;
            let schema_path = join_path(path, "json_schema");
            let schema_value = match schema.get("schema") {
                Some(value) => {
                    as_object(value, &join_path(&schema_path, "schema"), ctx)?;
                    value.clone()
                }
                None => {
                    ctx.losses.synthesized(
                        join_path(&schema_path, "schema"),
                        "OpenAI json_schema format omitted `schema`; an empty object schema was synthesized",
                        None,
                    );
                    json!({"type": "object"})
                }
            };
            let name = get_string(schema, "name", &schema_path, ctx)?;
            let description = get_string(schema, "description", &schema_path, ctx)?;
            let strict = get_bool(schema, "strict", &schema_path, ctx)?;
            ctx.unknown_fields(
                schema,
                &["name", "description", "schema", "strict"],
                &schema_path,
            );
            Some(OutputFormat::JsonSchema {
                name,
                description,
                schema: schema_value,
                strict,
            })
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown OpenAI response format `{other}`"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, &["type", "json_schema"], path);
    Ok(format)
}

fn decode_identity(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    let user = get_string(map, "user", "", ctx)?;
    let mut metadata_user = None;
    if let Some(metadata) = get_object(map, "metadata", "", ctx)? {
        for (key, value) in metadata {
            if key == "user_id" {
                if let Some(value) = value.as_str() {
                    metadata_user = Some(value.to_owned());
                } else if !value.is_null() {
                    ctx.losses.invalid(
                        "/metadata/user_id",
                        "metadata user_id must be a string",
                        Some(value),
                    );
                }
            } else if let Some(value) = value.as_str() {
                request.metadata.insert(key.clone(), value.to_owned());
            } else if !value.is_null() {
                ctx.losses.invalid(
                    crate::util::join_key("/metadata", key),
                    "OpenAI metadata values must be strings",
                    Some(value),
                );
            }
        }
    }
    match (user, metadata_user) {
        (Some(user), Some(metadata)) => {
            if user != metadata {
                ctx.losses.dropped(
                    "/metadata/user_id",
                    "both `user` and `metadata.user_id` were supplied; `metadata.user_id` was ignored",
                    Some(&Value::String(metadata)),
                );
            }
            request.metadata_user_id = Some(user);
        }
        (Some(user), None) => request.metadata_user_id = Some(user),
        (None, Some(metadata)) => request.metadata_user_id = Some(metadata),
        (None, None) => {}
    }
    Ok(())
}

fn decode_cache(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(options) = get_object(map, "prompt_cache_options", "", ctx)? {
        let ttl = match get_string(options, "ttl", "/prompt_cache_options", ctx)? {
            Some(ttl) if ttl == "30m" => Some(CacheTtl::ThirtyMinutes),
            Some(ttl) if ttl == "12h" => Some(CacheTtl::TwelveHours),
            Some(other) => {
                ctx.losses.dropped(
                    "/prompt_cache_options/ttl",
                    format!("unknown OpenAI cache TTL `{other}`"),
                    options.get("ttl"),
                );
                None
            }
            None => None,
        };
        let mode = match get_string(options, "mode", "/prompt_cache_options", ctx)?.as_deref() {
            Some("implicit") => Some(crate::ir::PromptCacheMode::Implicit),
            Some("explicit") => Some(crate::ir::PromptCacheMode::Explicit),
            Some(other) => {
                ctx.losses.dropped(
                    "/prompt_cache_options/mode",
                    format!("unknown OpenAI prompt cache mode `{other}`"),
                    options.get("mode"),
                );
                None
            }
            None => None,
        };
        request.prompt_cache_options = Some(crate::ir::PromptCacheOptions { mode, ttl });
        ctx.unknown_fields(options, &["ttl", "mode"], "/prompt_cache_options");
    }

    if let Some(retention) = get_string(map, "prompt_cache_retention", "", ctx)? {
        let retention = match retention.as_str() {
            "in_memory" => Some(crate::ir::PromptCacheRetention::InMemory),
            "24h" => Some(crate::ir::PromptCacheRetention::TwentyFourHours),
            other => {
                ctx.losses.dropped(
                    "/prompt_cache_retention",
                    format!("unknown OpenAI cache retention `{other}`"),
                    map.get("prompt_cache_retention"),
                );
                None
            }
        };
        request.prompt_cache_retention = retention;
    }
    Ok(())
}

pub(crate) fn encode(request: &Request, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let mut map = Map::new();
    map.insert("model".into(), Value::String(request.model.clone()));

    let mut messages = Vec::new();
    if !request.system.is_empty() {
        let mut message = Map::new();
        message.insert("role".into(), Value::String("system".into()));
        message.insert(
            "content".into(),
            encode_system_content(&request.system, "/system", ctx),
        );
        messages.push(Value::Object(message));
    }
    for (index, message) in request.messages.iter().enumerate() {
        encode_message(message, index, &mut messages, ctx);
    }
    if messages.is_empty() {
        ctx.losses.synthesized(
            "/messages",
            "all messages were dropped; an empty user message was inserted to keep the request valid",
            None,
        );
        let mut message = Map::new();
        message.insert("role".into(), Value::String("user".into()));
        message.insert("content".into(), Value::String(String::new()));
        messages.push(Value::Object(message));
    }
    map.insert("messages".into(), Value::Array(messages));

    if request.stream {
        map.insert("stream".into(), Value::Bool(true));
        let mut options = Map::new();
        options.insert("include_usage".into(), Value::Bool(true));
        if let Some(include) = request.include_obfuscation {
            options.insert("include_obfuscation".into(), Value::Bool(include));
        }
        map.insert("stream_options".into(), Value::Object(options));
    } else if request.include_obfuscation.is_some() {
        ctx.losses.dropped(
            crate::util::source_path(
                ctx.from,
                "stream",
                "stream_options/include_obfuscation",
                "stream_options/include_obfuscation",
            ),
            "`include_obfuscation` is only valid for streaming requests; it was dropped",
            None,
        );
    }

    if let Some(max_tokens) = request.max_tokens {
        let field = match ctx.options.max_tokens_field {
            crate::MaxTokensField::MaxCompletionTokens => "max_completion_tokens",
            crate::MaxTokensField::MaxTokens => "max_tokens",
        };
        map.insert(field.into(), Value::Number(max_tokens.into()));
    }
    if let Some(temperature) = request.temperature {
        let value = temperature.clamp(0.0, 2.0);
        if value != temperature {
            ctx.losses.approximated(
                "/temperature",
                "temperature was clamped to the OpenAI range 0..=2",
                None,
            );
        }
        map.insert("temperature".into(), json_number(value));
    }
    if let Some(top_p) = request.top_p {
        let value = top_p.clamp(0.0, 1.0);
        if value != top_p {
            ctx.losses.approximated(
                "/top_p",
                "top_p was clamped to the OpenAI range 0..=1",
                None,
            );
        }
        map.insert("top_p".into(), json_number(value));
    }
    if request.top_k.is_some() {
        ctx.losses.dropped(
            "/top_k",
            "OpenAI Chat Completions has no `top_k` parameter",
            None,
        );
    }
    if !request.stop_sequences.is_empty() {
        if request.stop_sequences.len() > 4 {
            ctx.losses.approximated(
                crate::util::source_path(ctx.from, "stop_sequences", "stop", "stop"),
                "OpenAI accepts at most 4 stop sequences; the extras were dropped",
                None,
            );
        }
        map.insert(
            "stop".into(),
            Value::Array(
                request
                    .stop_sequences
                    .iter()
                    .take(4)
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }

    let mut tool_kinds = std::collections::HashMap::new();
    if !request.tools.is_empty() {
        let mut tools = Vec::new();
        for (index, tool) in request.tools.iter().enumerate() {
            let fallback = format!("/tools/{index}");
            if let Some(value) = encode_tool(tool, &fallback, ctx) {
                let name = value
                    .get("function")
                    .or_else(|| value.get("custom"))
                    .and_then(|definition| definition.get("name"))
                    .and_then(Value::as_str);
                if let Some(name) = name {
                    tool_kinds.insert(name.to_owned(), tool.kind.clone());
                }
                tools.push(value);
            }
        }
        if !tools.is_empty() {
            map.insert("tools".into(), Value::Array(tools));
        }
    }

    if let Some(choice) = &request.tool_choice
        && let Some(choice) = encode_tool_choice(choice, &tool_kinds, ctx)
    {
        map.insert("tool_choice".into(), choice);
    }
    if let Some(parallel) = request.parallel_tool_calls {
        map.insert("parallel_tool_calls".into(), Value::Bool(parallel));
    }

    encode_reasoning(request, &mut map, ctx);
    if let Some(format) = &request.output_format {
        map.insert(
            "response_format".into(),
            encode_response_format(
                format,
                &crate::util::source_path(
                    ctx.from,
                    "output_config/format",
                    "response_format",
                    "text/format",
                ),
                ctx,
            ),
        );
    }
    if let Some(user) = &request.metadata_user_id {
        map.insert("user".into(), Value::String(user.clone()));
    }
    if !request.metadata.is_empty() {
        let mut metadata = Map::new();
        for (key, value) in &request.metadata {
            metadata.insert(key.clone(), Value::String(value.clone()));
        }
        map.insert("metadata".into(), Value::Object(metadata));
    }
    if let Some(store) = request.store {
        map.insert("store".into(), Value::Bool(store));
    }
    if let Some(moderation) = &request.moderation {
        map.insert("moderation".into(), moderation.clone());
    }
    if request.logprobs == Some(true) || request.top_logprobs.is_some() {
        map.insert("logprobs".into(), Value::Bool(true));
    } else if let Some(logprobs) = request.logprobs {
        map.insert("logprobs".into(), Value::Bool(logprobs));
    }
    if let Some(top_logprobs) = request.top_logprobs {
        map.insert("top_logprobs".into(), Value::Number(top_logprobs.into()));
    }
    if let Some(identifier) = &request.safety_identifier {
        map.insert(
            "safety_identifier".into(),
            Value::String(identifier.clone()),
        );
    }
    if let Some(key) = &request.prompt_cache_key {
        map.insert("prompt_cache_key".into(), Value::String(key.clone()));
    }
    if let Some(verbosity) = request.verbosity {
        let value = match verbosity {
            crate::ir::Verbosity::Low => "low",
            crate::ir::Verbosity::Medium => "medium",
            crate::ir::Verbosity::High => "high",
        };
        map.insert("verbosity".into(), Value::String(value.into()));
    }
    if let Some(tier) = request.service_tier {
        map.insert(
            "service_tier".into(),
            Value::String(service_tier_to_chat(tier, "/service_tier", ctx).into()),
        );
        if request.speed == Some(crate::ir::Speed::Fast)
            && ctx.from == crate::Format::AnthropicMessages
        {
            ctx.losses.dropped(
                "/speed",
                "OpenAI has a single service-tier field; the Anthropic `speed` was dropped",
                None,
            );
        }
    } else if request.speed == Some(crate::ir::Speed::Fast) {
        // Anthropic fast mode is exactly OpenAI's `service_tier: fast`.
        map.insert("service_tier".into(), Value::String("fast".into()));
    }
    if let Some(options) = &request.prompt_cache_options {
        let mut encoded = Map::new();
        if let Some(mode) = options.mode {
            encoded.insert(
                "mode".into(),
                Value::String(
                    match mode {
                        crate::ir::PromptCacheMode::Implicit => "implicit",
                        crate::ir::PromptCacheMode::Explicit => "explicit",
                    }
                    .into(),
                ),
            );
        }
        if let Some(ttl) = options.ttl {
            let value = match ttl {
                CacheTtl::ThirtyMinutes => "30m",
                other => {
                    ctx.losses.approximated(
                        "/prompt_cache_options/ttl",
                        format!(
                            "Chat Completions only supports a 30m top-level cache TTL; {other:?} was mapped to 30m"
                        ),
                        None,
                    );
                    "30m"
                }
            };
            encoded.insert("ttl".into(), Value::String(value.into()));
        }
        map.insert("prompt_cache_options".into(), Value::Object(encoded));
    }
    if let Some(retention) = request.prompt_cache_retention {
        map.insert(
            "prompt_cache_retention".into(),
            Value::String(
                match retention {
                    crate::ir::PromptCacheRetention::InMemory => "in_memory",
                    crate::ir::PromptCacheRetention::TwentyFourHours => "24h",
                }
                .into(),
            ),
        );
    }
    if let Some(cache) = &request.cache {
        let cache_path = crate::util::source_path(
            ctx.from,
            "cache_control",
            "prompt_cache_options",
            "prompt_cache_options",
        );
        if request.prompt_cache_options.is_some() {
            ctx.losses.dropped(
                cache_path,
                "both Anthropic cache_control and OpenAI prompt_cache_options were present; cache_control was ignored",
                None,
            );
        } else {
            let mut options = Map::new();
            options.insert("mode".into(), Value::String("implicit".into()));
            if let Some(ttl) = cache.ttl {
                if ttl != CacheTtl::ThirtyMinutes {
                    ctx.losses.approximated(
                        join_path(&cache_path, "ttl"),
                        format!(
                            "Anthropic cache TTL {ttl:?} mapped to Chat Completions' only supported top-level TTL 30m"
                        ),
                        None,
                    );
                }
                options.insert("ttl".into(), Value::String("30m".into()));
            }
            map.insert("prompt_cache_options".into(), Value::Object(options));
            ctx.losses.approximated(
                cache_path,
                "Anthropic top-level cache_control mapped to an OpenAI implicit prompt cache option",
                None,
            );
        }
    }

    Ok(Value::Object(map))
}

fn encode_message(message: &Message, index: usize, messages: &mut Vec<Value>, ctx: &mut Ctx<'_>) {
    let fallback = format!("/messages/{index}");
    let path = if message.source_path.is_empty() {
        fallback.as_str()
    } else {
        message.source_path.as_str()
    };
    match message.role {
        Role::System | Role::Developer => {
            let role = match message.role {
                Role::Developer => "developer",
                _ => "system",
            };
            let blocks: Vec<TextBlock> = message
                .content
                .iter()
                .filter_map(|block| match block {
                    Block::Text(text) => Some(text.clone()),
                    other => {
                        ctx.losses.dropped(
                            other.source_path_or(path),
                            format!(
                                "only text blocks are valid in an instruction message; dropped {}",
                                other.kind_name()
                            ),
                            None,
                        );
                        None
                    }
                })
                .collect();
            let mut map = Map::new();
            map.insert("role".into(), Value::String(role.into()));
            if blocks.is_empty() {
                ctx.losses.synthesized(
                    path,
                    "all instruction content was dropped; an empty message was inserted to keep the request valid",
                    None,
                );
                map.insert("content".into(), Value::String(String::new()));
            } else {
                map.insert(
                    "content".into(),
                    encode_system_content(&blocks, &join_path(path, "content"), ctx),
                );
            }
            if let Some(name) = &message.name {
                map.insert("name".into(), Value::String(name.clone()));
            }
            messages.push(Value::Object(map));
        }
        Role::User => {
            let mut tool_results = Vec::new();
            let mut other = Vec::new();
            let mut seen_other = false;
            let mut reordered = false;
            for (block_index, block) in message.content.iter().enumerate() {
                match block {
                    Block::ToolResult(result) => {
                        if seen_other {
                            reordered = true;
                        }
                        tool_results.push((block_index, result));
                    }
                    _ => {
                        seen_other = true;
                        other.push((block_index, block));
                    }
                }
            }
            if reordered {
                ctx.losses.reordered(
                    path,
                    "tool results were moved before user content to satisfy OpenAI ordering",
                );
            }
            let has_tool_results = !tool_results.is_empty();
            for (block_index, result) in tool_results {
                messages.push(encode_tool_result_message(
                    result,
                    &join_path(&join_path(path, "content"), &block_index.to_string()),
                    ctx,
                ));
            }
            let mut parts = Vec::new();
            for (block_index, block) in other {
                parts.extend(encode_user_block(
                    block,
                    &join_path(&join_path(path, "content"), &block_index.to_string()),
                    ctx,
                ));
            }
            if parts.is_empty() && !has_tool_results {
                if !message.content.is_empty() {
                    ctx.losses.synthesized(
                        path,
                        "all user content was dropped; an empty text part was inserted to keep the message valid",
                        None,
                    );
                }
                parts.push(empty_text_part());
            }
            if !parts.is_empty() {
                let mut map = Map::new();
                map.insert("role".into(), Value::String("user".into()));
                let content = if parts.len() == 1
                    && parts[0].get("type").and_then(Value::as_str) == Some("text")
                    && parts[0].get("prompt_cache_breakpoint").is_none()
                {
                    parts[0]
                        .as_object_mut()
                        .and_then(|part| part.remove("text"))
                        .unwrap_or_default()
                } else {
                    Value::Array(parts)
                };
                map.insert("content".into(), content);
                if let Some(name) = &message.name {
                    map.insert("name".into(), Value::String(name.clone()));
                }
                messages.push(Value::Object(map));
            }
        }
        Role::Assistant => {
            let payload = encode_assistant_blocks(&message.content, path, ctx);
            for text in &payload.text_blocks {
                if !text.logprobs.is_empty() {
                    ctx.losses.dropped(
                        join_path(text.source_path_or(path), "logprobs"),
                        "OpenAI assistant request messages have no logprobs field",
                        None,
                    );
                }
            }
            let mut map = Map::new();
            map.insert("role".into(), Value::String("assistant".into()));
            let has_tool_calls = !payload.tool_calls.is_empty();
            let content = if !payload.text_blocks.is_empty() {
                if payload.text_blocks.len() == 1 && payload.text_blocks[0].cache_control.is_none()
                {
                    Value::String(payload.text_blocks[0].text.clone())
                } else {
                    let parts = payload
                        .text_blocks
                        .iter()
                        .enumerate()
                        .map(|(part_index, block)| {
                            let fallback =
                                join_path(&join_path(path, "content"), &part_index.to_string());
                            encode_text_part(block, block.source_path_or(&fallback), ctx)
                        })
                        .collect();
                    Value::Array(parts)
                }
            } else if has_tool_calls {
                Value::Null
            } else {
                Value::String(String::new())
            };
            map.insert("content".into(), content);
            if let Some(refusal) = payload.refusal {
                map.insert("refusal".into(), Value::String(refusal));
            }
            if let Some(reasoning) = payload.reasoning
                && let Some(field) = crate::convert::thinking_field(ctx.options)
            {
                ctx.losses.approximated(
                    join_path(path, "content"),
                    format!(
                        "Anthropic thinking content was preserved in the non-standard OpenAI `{field}` field"
                    ),
                    None,
                );
                map.insert(field.into(), Value::String(reasoning));
            }
            if has_tool_calls {
                map.insert("tool_calls".into(), Value::Array(payload.tool_calls));
            }
            if let Some(name) = message.name.clone() {
                map.insert("name".into(), Value::String(name));
            }
            messages.push(Value::Object(map));
        }
    }
}

fn encode_tool(tool: &Tool, fallback_path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    let path = tool.source_path_or(fallback_path);
    match &tool.kind {
        ToolKind::Function => {
            if tool.cache_control.is_some() {
                ctx.losses.dropped(
                    join_path(path, "cache_control"),
                    "OpenAI tools cannot carry a cache breakpoint",
                    None,
                );
            }
            if tool.marker.is_some() {
                ctx.losses.dropped(
                    join_path(path, "type"),
                    "Anthropic client-tool type marker has no OpenAI equivalent",
                    None,
                );
            }
            let mut function = Map::new();
            let name = crate::util::sanitize_openai_chat_function_name(
                &tool.name,
                &join_path(path, "name"),
                ctx,
            );
            function.insert("name".into(), Value::String(name));
            if let Some(description) = &tool.description {
                function.insert("description".into(), Value::String(description.clone()));
            }
            function.insert("parameters".into(), tool.input_schema.clone());
            if let Some(strict) = tool.strict {
                function.insert("strict".into(), Value::Bool(strict));
            } else if ctx.from == crate::Format::OpenAiResponses {
                ctx.losses.approximated(
                    join_path(path, "strict"),
                    "Responses automatic strict-mode selection has no Chat Completions equivalent; the tool defaults to non-strict",
                    None,
                );
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("function".into()));
            map.insert("function".into(), Value::Object(function));
            Some(Value::Object(map))
        }
        ToolKind::Custom => {
            let mut custom = Map::new();
            custom.insert("name".into(), Value::String(tool.name.clone()));
            if let Some(description) = &tool.description {
                custom.insert("description".into(), Value::String(description.clone()));
            }
            if let Some(format) = &tool.custom_format {
                custom.insert("format".into(), nest_custom_format(format));
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("custom".into()));
            map.insert("custom".into(), Value::Object(custom));
            Some(Value::Object(map))
        }
        ToolKind::Server(value) => {
            ctx.losses.dropped(
                path,
                "Anthropic server-side tool definitions have no OpenAI Chat Completions equivalent",
                Some(value),
            );
            None
        }
    }
}

/// Normalize a Chat custom-tool grammar to the Responses flat shape used by
/// the IR. Text formats and unknown formats are left untouched.
fn flatten_custom_format(format: Value) -> Value {
    let Some(map) = format.as_object() else {
        return format;
    };
    if map.get("type").and_then(Value::as_str) != Some("grammar") {
        return format;
    }
    let Some(grammar) = map.get("grammar").and_then(Value::as_object) else {
        return format;
    };
    let (Some(definition), Some(syntax)) = (grammar.get("definition"), grammar.get("syntax"))
    else {
        return format;
    };
    json!({"type": "grammar", "definition": definition, "syntax": syntax})
}

/// Convert the IR's flat Responses custom-tool grammar to the Chat shape.
fn nest_custom_format(format: &Value) -> Value {
    let Some(map) = format.as_object() else {
        return format.clone();
    };
    if map.get("type").and_then(Value::as_str) != Some("grammar") {
        return format.clone();
    }
    let (Some(definition), Some(syntax)) = (map.get("definition"), map.get("syntax")) else {
        return format.clone();
    };
    json!({
        "type": "grammar",
        "grammar": {"definition": definition, "syntax": syntax}
    })
}

fn nest_allowed_tool(tool: &Value) -> Value {
    let Some(map) = tool.as_object() else {
        return tool.clone();
    };
    if map.get("type").and_then(Value::as_str) == Some("function")
        && let Some(name) = map.get("name").and_then(Value::as_str)
    {
        return json!({"type": "function", "function": {"name": name}});
    }
    if map.get("type").and_then(Value::as_str) == Some("custom")
        && let Some(name) = map.get("name").and_then(Value::as_str)
    {
        return json!({"type": "custom", "custom": {"name": name}});
    }
    tool.clone()
}

fn encode_tool_choice(
    choice: &ToolChoice,
    tool_kinds: &std::collections::HashMap<String, ToolKind>,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    match choice {
        ToolChoice::None => Some(Value::String("none".into())),
        ToolChoice::Auto => (!tool_kinds.is_empty()).then(|| Value::String("auto".into())),
        ToolChoice::Required => {
            if tool_kinds.is_empty() {
                ctx.losses.dropped(
                    "/tool_choice",
                    "OpenAI `required` tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                None
            } else {
                Some(Value::String("required".into()))
            }
        }
        ToolChoice::AllowedTools { mode, tools } => {
            let tools: Vec<Value> = tools.iter().map(nest_allowed_tool).collect();
            Some(json!({
                "type": "allowed_tools",
                "allowed_tools": {"mode": mode.as_str(), "tools": tools}
            }))
        }
        ToolChoice::Specific { name } => {
            if let Some(ToolKind::Custom) = tool_kinds.get(name) {
                let mut custom = Map::new();
                custom.insert("name".into(), Value::String(name.clone()));
                let mut map = Map::new();
                map.insert("type".into(), Value::String("custom".into()));
                map.insert("custom".into(), Value::Object(custom));
                return Some(Value::Object(map));
            }
            let name =
                crate::util::sanitize_openai_chat_function_name(name, "/tool_choice/name", ctx);
            if !tool_kinds.contains_key(&name) {
                ctx.losses.dropped(
                    "/tool_choice",
                    "the referenced tool definition was dropped, so the named tool_choice was removed",
                    Some(&Value::String(name)),
                );
                return None;
            }
            let mut function = Map::new();
            function.insert("name".into(), Value::String(name));
            let mut map = Map::new();
            map.insert("type".into(), Value::String("function".into()));
            map.insert("function".into(), Value::Object(function));
            Some(Value::Object(map))
        }
    }
}

fn encode_reasoning(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mode_path = crate::util::source_path(
        ctx.from,
        "thinking/type",
        "reasoning_effort",
        "reasoning/effort",
    );
    if request.reasoning.display.is_some() {
        ctx.losses.dropped(
            crate::util::source_path(
                ctx.from,
                "thinking/display",
                "reasoning_effort",
                "reasoning/summary",
            ),
            "OpenAI Chat Completions has no thinking display control",
            None,
        );
    }
    if let Some(effort) = request.reasoning.effort {
        map.insert(
            "reasoning_effort".into(),
            Value::String(effort_to_str(effort).into()),
        );
        if request.reasoning.mode.is_some() {
            ctx.losses.dropped(
                mode_path,
                "OpenAI only supports a reasoning effort value; the Anthropic thinking mode was dropped",
                None,
            );
        }
        if let Some(ReasoningMode::Enabled { budget_tokens }) = request.reasoning.mode {
            ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "thinking/budget_tokens",
                    "reasoning_effort",
                    "reasoning/effort",
                ),
                "OpenAI Chat Completions has no thinking budget",
                Some(&Value::Number(budget_tokens.into())),
            );
        }
        return;
    }
    match request.reasoning.mode {
        Some(ReasoningMode::Disabled) => {
            map.insert("reasoning_effort".into(), Value::String("none".into()));
        }
        Some(ReasoningMode::Enabled { budget_tokens }) => {
            ctx.losses.dropped(
                mode_path,
                "OpenAI Chat Completions has no explicit enabled-thinking mode",
                None,
            );
            ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "thinking/budget_tokens",
                    "reasoning_effort",
                    "reasoning/effort",
                ),
                "OpenAI Chat Completions has no thinking budget",
                Some(&Value::Number(budget_tokens.into())),
            );
        }
        Some(ReasoningMode::Adaptive) => {
            ctx.losses.dropped(
                mode_path,
                "OpenAI Chat Completions has no adaptive thinking mode",
                None,
            );
        }
        Some(ReasoningMode::BetweenTools) => {
            ctx.losses.dropped(
                mode_path,
                "OpenAI Chat Completions has no `between_tools` thinking mode",
                None,
            );
        }
        None => {}
    }
}

fn encode_response_format(format: &OutputFormat, path: &str, ctx: &mut Ctx<'_>) -> Value {
    match format {
        OutputFormat::JsonObject => {
            let mut map = Map::new();
            map.insert("type".into(), Value::String("json_object".into()));
            Value::Object(map)
        }
        OutputFormat::JsonSchema {
            name,
            description,
            schema,
            strict,
        } => {
            let name = match name {
                Some(name) => name.clone(),
                None => {
                    ctx.losses.synthesized(
                        join_path(path, "name"),
                        "OpenAI JSON schema requires a name; `structured_output` was synthesized",
                        None,
                    );
                    "structured_output".into()
                }
            };
            let mut json_schema = Map::new();
            json_schema.insert("name".into(), Value::String(name));
            if let Some(description) = description {
                json_schema.insert("description".into(), Value::String(description.clone()));
            }
            json_schema.insert("schema".into(), schema.clone());
            // Anthropic structured outputs always enforce the schema; OpenAI can
            // express exactly that with `strict: true`. Responses and Chat both
            // default to non-strict, so their values (including an omitted
            // default) pass through unchanged.
            let strict = match strict {
                Some(false) if ctx.from == crate::Format::AnthropicMessages => {
                    ctx.losses.approximated(
                        join_path(path, "strict"),
                        "OpenAI strict mode was disabled; Anthropic structured outputs always enforce the schema",
                        None,
                    );
                    true
                }
                Some(strict) => *strict,
                None if ctx.from == crate::Format::AnthropicMessages => true,
                None => false,
            };
            json_schema.insert("strict".into(), Value::Bool(strict));
            let mut map = Map::new();
            map.insert("type".into(), Value::String("json_schema".into()));
            map.insert("json_schema".into(), Value::Object(json_schema));
            Value::Object(map)
        }
    }
}

fn empty_text_part() -> Value {
    let mut part = Map::new();
    part.insert("type".into(), Value::String("text".into()));
    part.insert("text".into(), Value::String(String::new()));
    Value::Object(part)
}
