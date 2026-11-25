use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{effort_to_anthropic, service_tier_to_anthropic_request},
    ir::{
        Block, Effort, Message, OutputFormat, ReasoningMode, Request, Role, ServiceTier, TextBlock,
        Tool, ToolChoice, ToolKind, ToolResultBlock,
    },
    util::{
        Ctx, as_array, as_object, as_str, get_array, get_bool, get_f64, get_object, get_string,
        get_u64, join_path, json_number, required_string, type_name,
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
    let mut request = Request {
        model: required_string(map, "model", "", ctx)?,
        max_tokens: Some(
            get_u64(map, "max_tokens", "", ctx)?
                .ok_or_else(|| ctx.invalid("/max_tokens", "missing required field"))?,
        ),
        stream: get_bool(map, "stream", "", ctx)?.unwrap_or(false),
        temperature: get_f64(map, "temperature", "", ctx)?,
        top_p: get_f64(map, "top_p", "", ctx)?,
        top_k: get_u64(map, "top_k", "", ctx)?,
        store: Some(false),
        ..Request::default()
    };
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

    if let Some(tools) = get_array(map, "tools", "", ctx)? {
        for (index, tool) in tools.iter().enumerate() {
            request
                .tools
                .push(decode_tool(tool, &format!("/tools/{index}"), ctx)?);
        }
    }

    if let Some(choice) = map.get("tool_choice").filter(|value| !value.is_null()) {
        let (choice, disable_parallel) = decode_tool_choice(choice, "/tool_choice", ctx)?;
        request.tool_choice = choice;
        if let Some(disable) = disable_parallel {
            request.parallel_tool_calls = Some(!disable);
        }
    }

    if let Some(thinking) = map.get("thinking").filter(|value| !value.is_null()) {
        decode_thinking(thinking, &mut request, "/thinking", ctx)?;
    }
    if let Some(config) = map.get("output_config").filter(|value| !value.is_null()) {
        decode_output_config(config, &mut request, "/output_config", ctx)?;
    }

    if let Some(metadata) = get_object(map, "metadata", "", ctx)? {
        for (key, value) in metadata {
            if key == "user_id" {
                if let Some(user_id) = value.as_str() {
                    request.metadata_user_id = Some(user_id.to_owned());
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

    if map
        .get("cache_control")
        .is_some_and(|value| !value.is_null())
    {
        request.cache = decode_cache_control(map, "", ctx)?;
    }

    for field in [
        "container",
        "mcp_servers",
        "context_management",
        "diagnostics",
        "inference_geo",
        "user_profile_id",
        "workspace_id",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path("", field),
                format!("field `{field}` has no representation in OpenAI Chat Completions"),
                Some(value),
            );
        }
    }

    ctx.unknown_fields(map, REQUEST_KEYS, "");
    Ok(request)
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
    for field in [
        "allowed_callers",
        "defer_loading",
        "eager_input_streaming",
        "input_examples",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!("Anthropic tool field `{field}` has no OpenAI Chat Completions equivalent"),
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

pub(crate) fn encode(request: &Request, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let messages = normalize_tool_pairing(&request.messages, ctx);
    let mut map = Map::new();
    map.insert("model".into(), Value::String(request.model.clone()));
    match request.max_tokens {
        Some(max_tokens) => {
            map.insert("max_tokens".into(), Value::Number(max_tokens.into()));
        }
        None => {
            let max_tokens = ctx.options.default_max_tokens;
            ctx.losses.synthesized(
                "/max_tokens",
                format!("OpenAI request had no max token limit; Anthropic requires one, so {max_tokens} was used"),
                None,
            );
            map.insert(
                "max_tokens".into(),
                Value::Number((max_tokens as u64).into()),
            );
        }
    }

    let mut system = Vec::new();
    for (index, block) in request.system.iter().enumerate() {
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
    if !system.is_empty() {
        map.insert("system".into(), Value::Array(system));
    }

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
        if content.is_empty() {
            let path = if first_path.is_empty() {
                format!("/messages/{first_index}")
            } else {
                first_path
            };
            ctx.losses.synthesized(
                &path,
                "all message content was dropped; a single-space text block was inserted to keep the message valid",
                None,
            );
            // Anthropic requires `TextBlockParam.text` to be non-empty.
            content.push(json!({"type": "text", "text": " "}));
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
                            "/messages",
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
        ctx.losses.synthesized(
            "/messages",
            "all messages were dropped; a single-space user message was inserted to keep the request valid",
            None,
        );
        encoded_messages.push(json!({
            "role": "user",
            "content": [{"type": "text", "text": " "}]
        }));
    }
    map.insert("messages".into(), Value::Array(encoded_messages));

    if request.stream {
        map.insert("stream".into(), Value::Bool(true));
    }
    if let Some(temperature) = request.temperature {
        let value = temperature.clamp(0.0, 1.0);
        if value != temperature {
            ctx.losses.approximated(
                "/temperature",
                "temperature was clamped to the Anthropic range 0..=1",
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
                "top_p was clamped to the Anthropic range 0..=1",
                None,
            );
        }
        map.insert("top_p".into(), json_number(value));
    }
    if let Some(top_k) = request.top_k {
        map.insert("top_k".into(), Value::Number(top_k.into()));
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

    let mut tool_kinds = std::collections::HashMap::new();
    if !request.tools.is_empty() {
        let mut tools = Vec::new();
        for (index, tool) in request.tools.iter().enumerate() {
            let fallback = format!("/tools/{index}");
            if let Some(value) = encode_tool(tool, &fallback, ctx) {
                if let Some(name) = value.get("name").and_then(Value::as_str) {
                    tool_kinds.insert(name.to_owned(), tool.kind.clone());
                }
                tools.push(value);
            }
        }
        if !tools.is_empty() {
            map.insert("tools".into(), Value::Array(tools));
        }
    }

    if let Some(choice) = &request.tool_choice {
        if let Some(choice) =
            encode_tool_choice(choice, request.parallel_tool_calls, &tool_kinds, ctx)
        {
            map.insert("tool_choice".into(), choice);
        }
    } else if request.parallel_tool_calls == Some(false) && !tool_kinds.is_empty() {
        let mut choice = Map::new();
        choice.insert("type".into(), Value::String("auto".into()));
        choice.insert("disable_parallel_tool_use".into(), Value::Bool(true));
        map.insert("tool_choice".into(), Value::Object(choice));
    }

    encode_thinking(request, &mut map, ctx);

    if let Some(user_id) = &request.metadata_user_id {
        let user_id = if user_id.len() > 512 {
            let truncated = crate::util::truncate_utf8(user_id, 512).to_owned();
            ctx.losses.approximated(
                crate::util::source_path(ctx.from, "metadata/user_id", "user", "user"),
                "Anthropic metadata.user_id is limited to 512 bytes; the value was truncated",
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
    if request.store == Some(true) {
        ctx.losses
            .dropped("/store", "Anthropic Messages has no `store` option", None);
    }
    if let Some(moderation) = &request.moderation {
        ctx.losses.dropped(
            "/moderation",
            "Anthropic Messages has no moderation configuration",
            Some(moderation),
        );
    }
    if request.logprobs == Some(true) {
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
    if request.verbosity.is_some() {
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
    if let Some(cache) = &request.cache {
        let cache_path = cache.source_path.clone().unwrap_or_else(|| {
            crate::util::source_path(
                ctx.from,
                "cache_control",
                "prompt_cache_options",
                "prompt_cache_options",
            )
        });
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_path, ctx),
        );
    } else if let Some(options) = &request.prompt_cache_options {
        if options.mode.is_some() {
            ctx.losses.approximated(
                "/prompt_cache_options/mode",
                "Anthropic has no implicit/explicit prompt-cache mode; a top-level cache breakpoint was emitted",
                None,
            );
        }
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
            "OpenAI prompt_cache_options mapped to an Anthropic top-level cache_control",
            None,
        );
        if let Some(retention) = request.prompt_cache_retention {
            ctx.losses.approximated(
                "/prompt_cache_retention",
                format!("OpenAI cache retention {retention:?} has no Anthropic equivalent; it was dropped"),
                None,
            );
        }
    } else if let Some(retention) = request.prompt_cache_retention {
        ctx.losses.approximated(
            "/prompt_cache_retention",
            format!("OpenAI cache retention {retention:?} mapped to an Anthropic cache breakpoint"),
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
    }

    Ok(Value::Object(map))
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

/// Normalize OpenAI tool-call/tool-result ordering into Anthropic's contract:
/// every `tool_result` must immediately follow the assistant turn that issued
/// the corresponding `tool_use`, every `tool_use` must be answered, and all
/// `tool_result` blocks must come first in the merged user message.
fn normalize_tool_pairing(messages: &[Message], ctx: &mut Ctx<'_>) -> Vec<Message> {
    let mut output = Vec::with_capacity(messages.len());
    let mut pending: Vec<(String, String)> = Vec::new();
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
            for result in results {
                if pending_ids.contains(result.tool_use_id.as_str()) {
                    matched.insert(result.tool_use_id.clone());
                    ordered_results.push(Block::ToolResult(result));
                } else if ctx.dropped_tool_ids.contains(&result.tool_use_id) {
                    // `encode_block` reports the drop with the tool-call context.
                    ordered_results.push(Block::ToolResult(result));
                } else {
                    ctx.losses.dropped(
                        &result.source_path,
                        format!(
                            "tool_result `{}` does not answer a tool_use in the immediately preceding assistant message; the tool_result was dropped",
                            result.tool_use_id
                        ),
                        Some(&Value::String(result.tool_use_id.clone())),
                    );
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
            for block in &messages[index].content {
                if let Block::ToolUse(tool) = block {
                    pending.push((tool.id.clone(), tool.source_path.clone()));
                }
            }
        }
        output.push(messages[index].clone());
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

fn encode_tool(tool: &Tool, fallback_path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    let path = tool.source_path_or(fallback_path);
    match &tool.kind {
        ToolKind::Function => {
            let mut map = Map::new();
            map.insert("name".into(), Value::String(tool.name.clone()));
            if let Some(description) = &tool.description {
                map.insert("description".into(), Value::String(description.clone()));
            }
            map.insert("input_schema".into(), tool.input_schema.clone());
            if let Some(strict) = tool.strict {
                map.insert("strict".into(), Value::Bool(strict));
            } else if ctx.from == crate::Format::OpenAiResponses {
                ctx.losses.approximated(
                    join_path(path, "strict"),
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
            map.insert("name".into(), Value::String(tool.name.clone()));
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
            Some(Value::Object(map))
        }
        ToolKind::Server(value) => Some(value.clone()),
    }
}

fn encode_tool_choice(
    choice: &ToolChoice,
    parallel_tool_calls: Option<bool>,
    tool_kinds: &std::collections::HashMap<String, ToolKind>,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    let disable_parallel = parallel_tool_calls.map(|parallel| !parallel);
    let mut map = Map::new();
    match choice {
        ToolChoice::None => {
            map.insert("type".into(), Value::String("none".into()));
            // `disable_parallel_tool_use` is meaningless when no tool may be
            // called, so the parallel flag is not a loss here.
            return Some(Value::Object(map));
        }
        ToolChoice::Auto => {
            if tool_kinds.is_empty() {
                return None;
            }
            map.insert("type".into(), Value::String("auto".into()));
        }
        ToolChoice::Required => {
            if tool_kinds.is_empty() {
                ctx.losses.dropped(
                    "/tool_choice",
                    "Anthropic `any` tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                return None;
            }
            map.insert("type".into(), Value::String("any".into()));
        }
        ToolChoice::AllowedTools { .. } => {
            ctx.losses.dropped(
                "/tool_choice",
                "OpenAI `allowed_tools` has no Anthropic equivalent; the model may choose any tool",
                None,
            );
            if tool_kinds.is_empty() {
                return None;
            }
            map.insert("type".into(), Value::String("auto".into()));
        }
        ToolChoice::Specific { name } => {
            let Some(kind) = tool_kinds.get(name) else {
                ctx.losses.dropped(
                    "/tool_choice",
                    "the referenced tool definition was dropped, so the named tool_choice was removed",
                    Some(&Value::String(name.clone())),
                );
                return None;
            };
            if *kind == ToolKind::Custom {
                ctx.losses.approximated(
                    "/tool_choice",
                    "OpenAI custom tool choice mapped to a named Anthropic tool",
                    None,
                );
            }
            map.insert("type".into(), Value::String("tool".into()));
            map.insert("name".into(), Value::String(name.clone()));
        }
    }
    if let Some(disable) = disable_parallel {
        map.insert("disable_parallel_tool_use".into(), Value::Bool(disable));
    }
    Some(Value::Object(map))
}

fn encode_thinking(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(mode) = &request.reasoning.mode {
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
        // Fields of the JSON schema object in the source document.
        let schema_path = crate::util::source_path(
            ctx.from,
            "output_config/format",
            "response_format/json_schema",
            "text/format",
        );
        match format {
            OutputFormat::JsonObject => {
                let mut schema = Map::new();
                schema.insert("type".into(), Value::String("object".into()));
                let mut format = Map::new();
                format.insert("type".into(), Value::String("json_schema".into()));
                format.insert("schema".into(), Value::Object(schema));
                output_config.insert("format".into(), Value::Object(format));
                ctx.losses.approximated(
                    crate::util::source_path(
                        ctx.from,
                        "output_config/format",
                        "response_format",
                        "text/format",
                    ),
                    "OpenAI `json_object` mode mapped to an Anthropic JSON-schema format with `{type: object}`",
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
                let mut format = Map::new();
                format.insert("type".into(), Value::String("json_schema".into()));
                format.insert("schema".into(), schema.clone());
                output_config.insert("format".into(), Value::Object(format));
            }
        }
    }
    if !output_config.is_empty() {
        map.insert("output_config".into(), Value::Object(output_config));
    }
}
