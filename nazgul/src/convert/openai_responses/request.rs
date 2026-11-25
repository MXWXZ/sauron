use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{effort_to_str, service_tier_to_openai_request},
    ir::{
        AllowedToolsMode, Block, CacheTtl, Effort, Message, OutputFormat, ReasoningMode, Request,
        Role, ServiceTier, TextBlock, ThinkingBlock, Tool, ToolChoice, ToolKind, ToolResultBlock,
        ToolUseBlock, Verbosity,
    },
    util::{
        Ctx, as_array, as_object, get_array, get_bool, get_f64, get_object, get_string, get_u64,
        join_path, json_number, parse_tool_arguments, required_string, type_name,
    },
};

use super::content::{
    decode_message_content, decode_tool_output, encode_content_parts, encode_output_content_parts,
    encode_tool_output, plain_text_content,
};
use super::items;
use super::{INPUT_ITEM_KEYS, REQUEST_KEYS};
use crate::convert::openai_chat::response::parse_service_tier;

const FUNCTION_TOOL_KEYS: &[&str] = &[
    "type",
    "name",
    "description",
    "parameters",
    "strict",
    "async",
    "output_schema",
    "defer_loading",
    "allowed_callers",
];
const CUSTOM_TOOL_KEYS: &[&str] = &[
    "type",
    "name",
    "description",
    "format",
    "async",
    "defer_loading",
    "allowed_callers",
];

pub(crate) fn decode(value: &Value, ctx: &mut Ctx<'_>) -> Result<Request, Error> {
    let map = as_object(value, "", ctx)?;
    let mut request = Request {
        model: required_string(map, "model", "", ctx)?,
        max_tokens: get_u64(map, "max_output_tokens", "", ctx)?,
        stream: get_bool(map, "stream", "", ctx)?.unwrap_or(false),
        temperature: get_f64(map, "temperature", "", ctx)?,
        top_p: get_f64(map, "top_p", "", ctx)?,
        ..Request::default()
    };
    if let Some(max_tokens) = request.max_tokens
        && max_tokens < 16
    {
        return Err(ctx.invalid(
            "/max_output_tokens",
            "max_output_tokens must be at least 16",
        ));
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

    if let Some(instructions) = get_string(map, "instructions", "", ctx)? {
        request.system.push(TextBlock {
            text: instructions,
            cache_control: None,
            citations: Vec::new(),
            logprobs: Vec::new(),
            source_path: "/instructions".into(),
        });
    }

    if let Some(input) = map.get("input").filter(|value| !value.is_null()) {
        decode_input(input, &mut request, ctx)?;
    }
    repair_missing_tool_results(&mut request, ctx);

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

    if let Some(reasoning) = get_object(map, "reasoning", "", ctx)? {
        decode_reasoning(reasoning, &mut request, "/reasoning", ctx)?;
    }
    if let Some(text) = get_object(map, "text", "", ctx)? {
        decode_text_config(text, &mut request, "/text", ctx)?;
    }

    decode_identity(map, &mut request, ctx)?;
    decode_cache(map, &mut request, ctx)?;

    if let Some(tier) = get_string(map, "service_tier", "", ctx)? {
        let parsed = parse_service_tier(&tier, "/service_tier", ctx);
        if matches!(
            parsed,
            Some(ServiceTier::Fast) | Some(ServiceTier::Priority) | Some(ServiceTier::Ultrafast)
        ) {
            request.speed = Some(crate::ir::Speed::Fast);
        }
        request.service_tier = parsed;
    }

    if let Some(options) = get_object(map, "stream_options", "", ctx)? {
        request.include_obfuscation =
            get_bool(options, "include_obfuscation", "/stream_options", ctx)?;
        ctx.unknown_fields(options, &["include_obfuscation"], "/stream_options");
    }

    for field in [
        "previous_response_id",
        "conversation",
        "background",
        "background_options",
        "include",
        "max_tool_calls",
        "truncation",
        "context_management",
        "prompt",
        "access_programs",
        "image",
    ] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            let documented_default = match field {
                "background" => value.as_bool() == Some(false),
                "truncation" => value.as_str() == Some("disabled"),
                "include" => value.as_array().is_some_and(|items| items.is_empty()),
                _ => false,
            };
            if !documented_default {
                ctx.losses.dropped(
                    join_path("", field),
                    format!("field `{field}` has no representation in the target protocol"),
                    Some(value),
                );
            }
        }
    }
    request.moderation = map
        .get("moderation")
        .filter(|value| !value.is_null())
        .cloned();

    ctx.unknown_fields(map, REQUEST_KEYS, "");
    Ok(request)
}

fn decode_input(value: &Value, request: &mut Request, ctx: &mut Ctx<'_>) -> Result<(), Error> {
    match value {
        Value::String(text) => {
            request.messages.push(Message {
                role: Role::User,
                content: vec![Block::Text(TextBlock {
                    text: text.clone(),
                    source_path: "/input".into(),
                    ..Default::default()
                })],
                name: None,
                source_path: "/input".into(),
            });
            Ok(())
        }
        Value::Array(items) => {
            let mut leading_system = true;
            for (index, item) in items.iter().enumerate() {
                decode_input_item(
                    item,
                    &format!("/input/{index}"),
                    &mut leading_system,
                    request,
                    ctx,
                )?;
            }
            Ok(())
        }
        other => Err(ctx.invalid(
            "/input",
            format!("expected string or array, found {}", type_name(other)),
        )),
    }
}

/// Append a tool call to the immediately preceding assistant turn when that turn
/// already consists of tool calls only. Responses represents parallel calls as
/// consecutive items; Chat and Anthropic require them in one assistant message.
fn push_tool_use(messages: &mut Vec<Message>, block: Block, path: &str) {
    if let Some(last) = messages.last_mut()
        && last.role == Role::Assistant
        && !last.content.is_empty()
        && last
            .content
            .iter()
            .all(|item| matches!(item, Block::ToolUse(_)))
    {
        last.content.push(block);
        return;
    }
    messages.push(Message {
        role: Role::Assistant,
        content: vec![block],
        name: None,
        source_path: path.to_owned(),
    });
}

/// Append a tool result to the immediately preceding user turn when that turn
/// already consists of tool results only, keeping parallel results together.
fn push_tool_result(messages: &mut Vec<Message>, block: Block, path: &str) {
    if let Some(last) = messages.last_mut()
        && last.role == Role::User
        && !last.content.is_empty()
        && last
            .content
            .iter()
            .all(|item| matches!(item, Block::ToolResult(_)))
    {
        last.content.push(block);
        return;
    }
    messages.push(Message {
        role: Role::User,
        content: vec![block],
        name: None,
        source_path: path.to_owned(),
    });
}

/// Every assistant tool call needs a matching user tool result for the target
/// protocols. Synthesize an error result for calls that have none and report
/// the loss instead of emitting an invalid request.
fn repair_missing_tool_results(request: &mut Request, ctx: &mut Ctx<'_>) {
    let mut index = 0;
    while index < request.messages.len() {
        if request.messages[index].role != Role::Assistant {
            index += 1;
            continue;
        }
        let calls: Vec<(String, String)> = request.messages[index]
            .content
            .iter()
            .filter_map(|block| match block {
                Block::ToolUse(tool) => Some((tool.id.clone(), tool.source_path.clone())),
                _ => None,
            })
            .collect();
        if calls.is_empty() {
            index += 1;
            continue;
        }
        let mut answered = HashSet::new();
        let mut scan = index + 1;
        while scan < request.messages.len() && request.messages[scan].role == Role::User {
            let mut all_results = true;
            for block in &request.messages[scan].content {
                match block {
                    Block::ToolResult(result) => {
                        if calls.iter().any(|(id, _)| id == &result.tool_use_id) {
                            answered.insert(result.tool_use_id.clone());
                        }
                    }
                    _ => all_results = false,
                }
            }
            scan += 1;
            if !all_results {
                break;
            }
        }
        let missing: Vec<(String, String)> = calls
            .into_iter()
            .filter(|(id, _)| !answered.contains(id))
            .collect();
        if missing.is_empty() {
            index += 1;
            continue;
        }
        let mut content = Vec::new();
        for (id, path) in &missing {
            ctx.losses.synthesized(
                path,
                format!(
                    "tool_use `{id}` has no matching tool_result; an error tool_result was synthesized to keep the request valid"
                ),
                Some(&Value::String(id.clone())),
            );
            content.push(Block::ToolResult(ToolResultBlock {
                tool_use_id: id.clone(),
                content: vec![Block::Text(TextBlock {
                    text: "Tool result missing".into(),
                    source_path: String::new(),
                    ..Default::default()
                })],
                is_error: Some(true),
                cache_control: None,
                toolset_name: None,
                source_path: String::new(),
            }));
        }
        request.messages.insert(
            index + 1,
            Message {
                role: Role::User,
                content,
                name: None,
                source_path: String::new(),
            },
        );
        index += 2;
    }
}

fn decode_input_item(
    value: &Value,
    path: &str,
    leading_system: &mut bool,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    let map = as_object(value, path, ctx)?;
    let kind = get_string(map, "type", path, ctx)?.unwrap_or_else(|| "message".into());
    match kind.as_str() {
        "message" => {
            let role = required_string(map, "role", path, ctx)?;
            let content = map
                .get("content")
                .ok_or_else(|| ctx.invalid(path, "message item is missing `content`"))?;
            let blocks = decode_message_content(content, &join_path(path, "content"), ctx)?;
            if let Some(phase) = get_string(map, "phase", path, ctx)? {
                ctx.losses.dropped(
                    join_path(path, "phase"),
                    format!(
                        "Responses message phase `{phase}` has no representation in the target protocol"
                    ),
                    map.get("phase"),
                );
            }
            ctx.unknown_fields(map, INPUT_ITEM_KEYS, path);
            match role.as_str() {
                "system" | "developer" => {
                    let mut text_blocks = Vec::new();
                    for block in blocks {
                        match block {
                            Block::Text(text) => text_blocks.push(text),
                            other => ctx.losses.dropped(
                                other.source_path_or(path),
                                format!(
                                    "only text blocks are valid in an instruction message; dropped {}",
                                    other.kind_name()
                                ),
                                None,
                            ),
                        }
                    }
                    if role == "system" && *leading_system {
                        request.system.extend(text_blocks);
                    } else {
                        *leading_system = false;
                        request.messages.push(Message {
                            role: if role == "developer" {
                                Role::Developer
                            } else {
                                Role::System
                            },
                            content: text_blocks.into_iter().map(Block::Text).collect(),
                            name: None,
                            source_path: path.to_owned(),
                        });
                    }
                }
                "user" => {
                    *leading_system = false;
                    request.messages.push(Message {
                        role: Role::User,
                        content: blocks,
                        name: None,
                        source_path: path.to_owned(),
                    });
                }
                "assistant" => {
                    *leading_system = false;
                    request.messages.push(Message {
                        role: Role::Assistant,
                        content: blocks,
                        name: None,
                        source_path: path.to_owned(),
                    });
                }
                other => {
                    return Err(ctx.invalid(
                        &join_path(path, "role"),
                        format!("unknown Responses message role `{other}`"),
                    ));
                }
            }
        }
        "function_call" | "custom_tool_call" => {
            *leading_system = false;
            let block = decode_tool_call_item(map, &kind, path, ctx)?;
            push_tool_use(&mut request.messages, block, path);
        }
        "function_call_output" | "custom_tool_call_output" => {
            *leading_system = false;
            let block = decode_tool_output_item(map, path, ctx)?;
            push_tool_result(&mut request.messages, block, path);
        }
        "reasoning" => {
            *leading_system = false;
            if let Some(block) = decode_reasoning_item(map, path, ctx)? {
                request.messages.push(Message {
                    role: Role::Assistant,
                    content: vec![block],
                    name: None,
                    source_path: path.to_owned(),
                });
            }
        }
        "item_reference" => {
            ctx.losses.dropped(
                path,
                "`item_reference` requires server-side response state and cannot be converted",
                Some(value),
            );
        }
        other => {
            ctx.losses.dropped(
                path,
                format!(
                    "Responses item type `{other}` has no representation in the target protocol"
                ),
                Some(value),
            );
        }
    }
    Ok(())
}

pub(crate) fn decode_tool_call_item(
    map: &Map<String, Value>,
    kind: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Block, Error> {
    let id = required_string(map, "call_id", path, ctx)?;
    let name = required_string(map, "name", path, ctx)?;
    for field in ["namespace", "caller"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!("tool call `{field}` has no representation in the target protocol"),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(map, INPUT_ITEM_KEYS, path);
    if kind == "custom_tool_call" {
        let raw_input = get_string(map, "input", path, ctx)?.unwrap_or_default();
        Ok(Block::ToolUse(ToolUseBlock {
            id,
            name,
            input: json!({"input": raw_input}),
            custom_input: Some(raw_input),
            cache_control: None,
            caller: None,
            toolset_name: None,
            source_path: path.to_owned(),
        }))
    } else {
        let arguments = get_string(map, "arguments", path, ctx)?.unwrap_or_default();
        let input = parse_tool_arguments(&arguments, &join_path(path, "arguments"), ctx);
        Ok(Block::ToolUse(ToolUseBlock {
            id,
            name,
            input,
            custom_input: None,
            cache_control: None,
            caller: None,
            toolset_name: None,
            source_path: path.to_owned(),
        }))
    }
}

pub(crate) fn decode_tool_output_item(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Block, Error> {
    let tool_use_id = required_string(map, "call_id", path, ctx)?;
    if map.get("name").is_some_and(|value| !value.is_null()) {
        ctx.losses.dropped(
            join_path(path, "name"),
            "tool results have no tool name in the target protocol",
            map.get("name"),
        );
    }
    for field in ["caller", "namespace"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!("tool output field `{field}` has no representation in the target protocol"),
                Some(value),
            );
        }
    }
    let output = map
        .get("output")
        .ok_or_else(|| ctx.invalid(path, "tool output item is missing `output`"))?;
    let content = decode_tool_output(output, &join_path(path, "output"), ctx)?;
    ctx.unknown_fields(map, INPUT_ITEM_KEYS, path);
    Ok(Block::ToolResult(ToolResultBlock {
        tool_use_id,
        content,
        is_error: None,
        cache_control: None,
        toolset_name: None,
        source_path: path.to_owned(),
    }))
}

pub(crate) fn decode_reasoning_item(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let summary = decode_reasoning_parts(map, "summary", "summary_text", path, ctx)?;
    let content = decode_reasoning_parts(map, "content", "reasoning_text", path, ctx)?;
    let signature = get_string(map, "encrypted_content", path, ctx)?;
    ctx.unknown_fields(map, INPUT_ITEM_KEYS, path);

    let text = match (content.is_empty(), summary.is_empty()) {
        (false, true) => content,
        (true, false) => {
            ctx.losses.approximated(
                join_path(path, "summary"),
                "Responses reasoning summary was mapped to raw reasoning text; the summary/content distinction is lost",
                None,
            );
            summary
        }
        (false, false) => {
            ctx.losses.approximated(
                join_path(path, "summary"),
                "Responses reasoning summary was appended to the reasoning content; the distinction is lost",
                None,
            );
            format!("{content}\n\n{summary}")
        }
        (true, true) => {
            if signature.is_none() {
                ctx.losses.dropped(
                    path,
                    "reasoning item has neither text nor encrypted content",
                    Some(&Value::Object(map.clone())),
                );
                return Ok(None);
            }
            String::new()
        }
    };
    Ok(Some(Block::Thinking(ThinkingBlock {
        text,
        signature,
        source_path: path.to_owned(),
    })))
}

fn decode_reasoning_parts(
    map: &Map<String, Value>,
    field: &str,
    expected_type: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<String, Error> {
    let Some(parts) = map.get(field).filter(|value| !value.is_null()) else {
        return Ok(String::new());
    };
    let parts = as_array(parts, &join_path(path, field), ctx)?;
    let mut text = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let part_path = join_path(&join_path(path, field), &index.to_string());
        let part = as_object(part, &part_path, ctx)?;
        let kind = required_string(part, "type", &part_path, ctx)?;
        if kind != expected_type {
            ctx.losses.dropped(
                &part_path,
                format!("unexpected reasoning part type `{kind}`"),
                Some(&Value::Object(part.clone())),
            );
            continue;
        }
        text.push(required_string(part, "text", &part_path, ctx)?);
        ctx.unknown_fields(part, &["type", "text"], &part_path);
    }
    Ok(text.join("\n"))
}

fn decode_tool(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Option<Tool>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = get_string(map, "type", path, ctx)?.unwrap_or_else(|| "function".into());
    let tool = match kind.as_str() {
        "function" => {
            let name = required_string(map, "name", path, ctx)?;
            let description = get_string(map, "description", path, ctx)?;
            let input_schema = match map.get("parameters") {
                None | Some(Value::Null) => {
                    ctx.losses.synthesized(
                        join_path(path, "parameters"),
                        "Responses function omitted `parameters`; an empty object schema was synthesized",
                        None,
                    );
                    json!({"type": "object"})
                }
                Some(value) => {
                    as_object(value, &join_path(path, "parameters"), ctx)?;
                    value.clone()
                }
            };
            let strict = get_bool(map, "strict", path, ctx)?;
            for field in ["async", "output_schema", "defer_loading", "allowed_callers"] {
                if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(path, field),
                        format!("Responses function tool field `{field}` has no target equivalent"),
                        Some(value),
                    );
                }
            }
            ctx.unknown_fields(map, FUNCTION_TOOL_KEYS, path);
            Some(Tool {
                name,
                description,
                input_schema,
                strict,
                cache_control: None,
                kind: ToolKind::Function,
                custom_format: None,
                source_path: path.to_owned(),
                marker: None,
            })
        }
        "custom" => {
            let name = required_string(map, "name", path, ctx)?;
            let description = get_string(map, "description", path, ctx)?;
            let custom_format = map.get("format").filter(|value| !value.is_null()).cloned();
            if let Some(format) = &custom_format {
                as_object(format, &join_path(path, "format"), ctx)?;
            }
            for field in ["async", "defer_loading", "allowed_callers"] {
                if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(path, field),
                        format!("Responses custom tool field `{field}` has no target equivalent"),
                        Some(value),
                    );
                }
            }
            ctx.unknown_fields(map, CUSTOM_TOOL_KEYS, path);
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
                format!("Responses built-in tool type `{other}` has no target representation"),
                Some(value),
            );
            None
        }
    };
    Ok(tool)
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
                    format!("unknown Responses tool choice `{other}`"),
                    Some(value),
                );
                None
            }
        });
    }
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let choice = match kind.as_str() {
        "function" | "custom" => Some(ToolChoice::Specific {
            name: required_string(map, "name", path, ctx)?,
        }),
        "allowed_tools" => {
            let mode = match required_string(map, "mode", path, ctx)?.as_str() {
                "auto" => AllowedToolsMode::Auto,
                "required" => AllowedToolsMode::Required,
                other => {
                    return Err(ctx.invalid(
                        &join_path(path, "mode"),
                        format!("unknown allowed_tools mode `{other}`"),
                    ));
                }
            };
            let tools = get_array(map, "tools", path, ctx)?
                .ok_or_else(|| ctx.invalid(path, "allowed_tools choice is missing `tools`"))?
                .clone();
            Some(ToolChoice::AllowedTools { mode, tools })
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("Responses tool choice type `{other}` has no target equivalent"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, &["type", "name", "mode", "tools"], path);
    Ok(choice)
}

fn decode_reasoning(
    map: &Map<String, Value>,
    request: &mut Request,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(effort) = get_string(map, "effort", path, ctx)? {
        match effort.as_str() {
            "none" => request.reasoning.mode = Some(ReasoningMode::Disabled),
            "minimal" => request.reasoning.effort = Some(Effort::Minimal),
            "low" => request.reasoning.effort = Some(Effort::Low),
            "medium" => request.reasoning.effort = Some(Effort::Medium),
            "high" => request.reasoning.effort = Some(Effort::High),
            "xhigh" => request.reasoning.effort = Some(Effort::Xhigh),
            "max" => request.reasoning.effort = Some(Effort::Max),
            other => ctx.losses.dropped(
                join_path(path, "effort"),
                format!("unknown Responses reasoning effort `{other}`"),
                map.get("effort"),
            ),
        }
    }
    let mut summary = get_string(map, "summary", path, ctx)?;
    if summary.is_none()
        && let Some(value) = get_string(map, "generate_summary", path, ctx)?
    {
        ctx.losses.approximated(
            join_path(path, "generate_summary"),
            "deprecated `generate_summary` mapped to `summary`",
            None,
        );
        summary = Some(value);
    }
    if let Some(summary) = summary {
        match summary.as_str() {
            "auto" | "concise" | "detailed" => {
                ctx.losses.dropped(
                    join_path(path, "summary"),
                    format!(
                        "Responses reasoning summary `{summary}` has no representation in the target protocol"
                    ),
                    map.get("summary"),
                );
            }
            other => ctx.losses.dropped(
                join_path(path, "summary"),
                format!("unknown Responses reasoning summary `{other}`"),
                map.get("summary"),
            ),
        }
    }
    for field in ["mode", "context"] {
        if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
            ctx.losses.dropped(
                join_path(path, field),
                format!(
                    "Responses reasoning `{field}` has no representation in the target protocol"
                ),
                Some(value),
            );
        }
    }
    ctx.unknown_fields(
        map,
        &["effort", "summary", "generate_summary", "mode", "context"],
        path,
    );
    Ok(())
}

fn decode_text_config(
    map: &Map<String, Value>,
    request: &mut Request,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(format) = map.get("format").filter(|value| !value.is_null()) {
        let format_path = join_path(path, "format");
        let format = as_object(format, &format_path, ctx)?;
        let kind = required_string(format, "type", &format_path, ctx)?;
        request.output_format = match kind.as_str() {
            "text" => None,
            "json_object" => Some(OutputFormat::JsonObject),
            "json_schema" => {
                let name = get_string(format, "name", &format_path, ctx)?;
                let name = match name {
                    Some(name) => Some(name),
                    None => {
                        ctx.losses.synthesized(
                            join_path(&format_path, "name"),
                            "Responses JSON schema omitted `name`; `structured_output` was synthesized",
                            None,
                        );
                        Some("structured_output".into())
                    }
                };
                let description = get_string(format, "description", &format_path, ctx)?;
                let schema = match format.get("schema") {
                    Some(value) => {
                        as_object(value, &join_path(&format_path, "schema"), ctx)?;
                        value.clone()
                    }
                    None => {
                        ctx.losses.synthesized(
                            join_path(&format_path, "schema"),
                            "Responses JSON schema omitted `schema`; an empty object schema was synthesized",
                            None,
                        );
                        json!({"type": "object"})
                    }
                };
                let strict = get_bool(format, "strict", &format_path, ctx)?;
                ctx.unknown_fields(
                    format,
                    &["type", "name", "description", "schema", "strict"],
                    &format_path,
                );
                Some(OutputFormat::JsonSchema {
                    name,
                    description,
                    schema,
                    strict,
                })
            }
            other => {
                ctx.losses.dropped(
                    &format_path,
                    format!("unknown Responses text format `{other}`"),
                    Some(&Value::Object(format.clone())),
                );
                None
            }
        };
    }
    if let Some(verbosity) = get_string(map, "verbosity", path, ctx)? {
        request.verbosity = match verbosity.as_str() {
            "low" => Some(Verbosity::Low),
            "medium" => Some(Verbosity::Medium),
            "high" => Some(Verbosity::High),
            other => {
                ctx.losses.dropped(
                    join_path(path, "verbosity"),
                    format!("unknown Responses verbosity `{other}`"),
                    map.get("verbosity"),
                );
                None
            }
        };
    }
    ctx.unknown_fields(map, &["format", "verbosity"], path);
    Ok(())
}

fn decode_identity(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    // Responses defaults to storing responses when `store` is omitted.
    request.store = Some(get_bool(map, "store", "", ctx)?.unwrap_or(true));
    request.safety_identifier = get_string(map, "safety_identifier", "", ctx)?;
    request.prompt_cache_key = get_string(map, "prompt_cache_key", "", ctx)?;
    if let Some(value) = get_u64(map, "top_logprobs", "", ctx)? {
        if value > 20 {
            return Err(ctx.invalid("/top_logprobs", "top_logprobs must be between 0 and 20"));
        }
        request.top_logprobs = Some(value);
    }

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
                    "Responses metadata values must be strings",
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
                    format!("unknown Responses cache TTL `{other}`"),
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
                    format!("unknown Responses prompt cache mode `{other}`"),
                    options.get("mode"),
                );
                None
            }
            None => None,
        };
        request.prompt_cache_options = Some(crate::ir::PromptCacheOptions { mode, ttl });
        for field in ["prewarm", "comparison_response_id"] {
            if let Some(value) = options.get(field).filter(|value| !value.is_null()) {
                if field == "prewarm" && value.as_bool() == Some(false) {
                    continue;
                }
                ctx.losses.dropped(
                    join_path("/prompt_cache_options", field),
                    format!("Responses prompt cache option `{field}` has no target equivalent"),
                    Some(value),
                );
            }
        }
        ctx.unknown_fields(
            options,
            &["ttl", "mode", "prewarm", "comparison_response_id"],
            "/prompt_cache_options",
        );
    }

    if let Some(retention) = get_string(map, "prompt_cache_retention", "", ctx)? {
        let retention = match retention.as_str() {
            "in_memory" => Some(crate::ir::PromptCacheRetention::InMemory),
            "24h" => Some(crate::ir::PromptCacheRetention::TwentyFourHours),
            other => {
                ctx.losses.dropped(
                    "/prompt_cache_retention",
                    format!("unknown Responses cache retention `{other}`"),
                    map.get("prompt_cache_retention"),
                );
                None
            }
        };
        request.prompt_cache_retention = retention;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// Map an IR cache TTL to the Responses `prompt_cache_options.ttl` values,
/// reporting the nearest longer retention when the exact TTL is unavailable.
fn encode_responses_cache_ttl(
    ttl: CacheTtl,
    path: &str,
    source: &str,
    ctx: &mut Ctx<'_>,
) -> &'static str {
    match ttl {
        CacheTtl::ThirtyMinutes => "30m",
        CacheTtl::TwelveHours => "12h",
        CacheTtl::FiveMinutes => {
            ctx.losses.approximated(
                path,
                format!(
                    "{source}5m cache TTL mapped to the Responses 30m minimum (longer retention)"
                ),
                None,
            );
            "30m"
        }
        CacheTtl::OneHour => {
            ctx.losses.approximated(
                path,
                format!(
                    "{source}1h cache TTL mapped to the Responses 12h retention (longer retention)"
                ),
                None,
            );
            "12h"
        }
    }
}

pub(crate) fn encode(request: &Request, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let mut map = Map::new();
    map.insert("model".into(), Value::String(request.model.clone()));

    let mut input = Vec::new();
    if !request.system.is_empty() {
        let plain = request.system.len() == 1
            && request.system[0].cache_control.is_none()
            && request.system[0].citations.is_empty();
        if plain {
            map.insert(
                "instructions".into(),
                Value::String(request.system[0].text.clone()),
            );
        } else {
            let blocks: Vec<Block> = request.system.iter().cloned().map(Block::Text).collect();
            input.push(encode_easy_message("system", &blocks, "/system", ctx));
        }
    }

    let custom_calls = custom_call_ids(&request.messages);
    for (index, message) in request.messages.iter().enumerate() {
        encode_message(message, index, &custom_calls, &mut input, ctx);
    }
    if input.is_empty() {
        ctx.losses.synthesized(
            "/input",
            "all input was dropped; an empty user message was inserted to keep the request valid",
            None,
        );
        input.push(json!({"role": "user", "content": ""}));
    }
    map.insert("input".into(), Value::Array(input));

    if let Some(max_tokens) = request.max_tokens {
        if max_tokens < 16 {
            ctx.losses.approximated(
                "/max_output_tokens",
                "Responses requires at least 16 output tokens; the limit was raised to 16",
                Some(&Value::Number(max_tokens.into())),
            );
            map.insert("max_output_tokens".into(), Value::Number(16.into()));
        } else {
            map.insert("max_output_tokens".into(), Value::Number(max_tokens.into()));
        }
    }
    if let Some(temperature) = request.temperature {
        let value = temperature.clamp(0.0, 2.0);
        if value != temperature {
            ctx.losses.approximated(
                "/temperature",
                "temperature was clamped to the Responses range 0..=2",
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
                "top_p was clamped to the Responses range 0..=1",
                None,
            );
        }
        map.insert("top_p".into(), json_number(value));
    }
    if request.top_k.is_some() {
        ctx.losses
            .dropped("/top_k", "OpenAI Responses has no `top_k` parameter", None);
    }
    if !request.stop_sequences.is_empty() {
        ctx.losses.dropped(
            crate::util::source_path(ctx.from, "stop_sequences", "stop", "stop"),
            "OpenAI Responses has no stop sequences",
            None,
        );
    }
    if request.stream {
        map.insert("stream".into(), Value::Bool(true));
        if let Some(include) = request.include_obfuscation {
            map.insert(
                "stream_options".into(),
                json!({"include_obfuscation": include}),
            );
        }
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

    let mut tool_kinds = HashMap::new();
    if !request.tools.is_empty() {
        let mut tools = Vec::new();
        for (index, tool) in request.tools.iter().enumerate() {
            let fallback = format!("/tools/{index}");
            if let Some((value, name)) = encode_tool(tool, &fallback, ctx) {
                tool_kinds.insert(name, tool.kind.clone());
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
    encode_text_config(request, &mut map, ctx);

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
    if let Some(identifier) = &request.safety_identifier {
        map.insert(
            "safety_identifier".into(),
            Value::String(identifier.clone()),
        );
    }
    if let Some(key) = &request.prompt_cache_key {
        map.insert("prompt_cache_key".into(), Value::String(key.clone()));
    }
    encode_logprobs(request, &mut map, ctx);

    if let Some(tier) = request.service_tier {
        map.insert(
            "service_tier".into(),
            Value::String(service_tier_to_openai_request(tier, "/service_tier", ctx).into()),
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
            let value = encode_responses_cache_ttl(ttl, "/prompt_cache_options/ttl", "", ctx);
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
                let value = encode_responses_cache_ttl(
                    ttl,
                    &join_path(&cache_path, "ttl"),
                    "Anthropic ",
                    ctx,
                );
                options.insert("ttl".into(), Value::String(value.into()));
            }
            map.insert("prompt_cache_options".into(), Value::Object(options));
        }
    }

    Ok(Value::Object(map))
}

fn encode_logprobs(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(top) = request.top_logprobs {
        map.insert("top_logprobs".into(), Value::Number(top.into()));
    } else if request.logprobs == Some(true) {
        ctx.losses.dropped(
            crate::util::source_path(ctx.from, "logprobs", "logprobs", "logprobs"),
            "OpenAI Responses requires `top_logprobs` to request log probabilities; `logprobs` was dropped",
            None,
        );
    }
}

fn custom_call_ids(messages: &[Message]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for message in messages {
        for block in &message.content {
            if let Block::ToolUse(tool) = block
                && tool.custom_input.is_some()
            {
                ids.insert(tool.id.clone());
            }
        }
    }
    ids
}

fn encode_message(
    message: &Message,
    index: usize,
    custom_calls: &HashSet<String>,
    input: &mut Vec<Value>,
    ctx: &mut Ctx<'_>,
) {
    let fallback = format!("/input/{index}");
    let path = message.source_path_or(&fallback);
    if message.name.is_some() {
        ctx.losses.dropped(
            join_path(path, "name"),
            "Responses input messages have no per-message name",
            None,
        );
    }
    match message.role {
        Role::System | Role::Developer => {
            let role = match message.role {
                Role::Developer => "developer",
                _ => "system",
            };
            let blocks: Vec<Block> = message
                .content
                .iter()
                .filter_map(|block| match block {
                    Block::Text(text) => Some(Block::Text(text.clone())),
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
            if blocks.is_empty() {
                ctx.losses.synthesized(
                    path,
                    "all instruction content was dropped; an empty instruction message was inserted",
                    None,
                );
                input.push(json!({"role": role, "content": ""}));
            } else {
                input.push(encode_easy_message(role, &blocks, path, ctx));
            }
        }
        Role::User => {
            let mut parts = Vec::new();
            let content_path = join_path(path, "content");
            for (block_index, block) in message.content.iter().enumerate() {
                let fallback = join_path(&content_path, &block_index.to_string());
                let block_path = block.source_path_or(&fallback);
                match block {
                    Block::ToolResult(result) => {
                        flush_user_parts(&mut parts, input);
                        input.push(encode_tool_result(result, block_path, custom_calls, ctx));
                    }
                    Block::Text(_) | Block::Image(_) | Block::Document(_) | Block::Audio(_) => {
                        let mut encoded =
                            encode_content_parts(std::slice::from_ref(block), &content_path, ctx);
                        parts.append(&mut encoded);
                    }
                    other => {
                        ctx.losses.dropped(
                            block_path,
                            format!(
                                "this block type cannot appear in a Responses user message: {}",
                                other.kind_name()
                            ),
                            None,
                        );
                    }
                }
            }
            flush_user_parts(&mut parts, input);
            if parts.is_empty() && message.content.is_empty() {
                ctx.losses.synthesized(
                    path,
                    "empty user message was preserved as an empty text message",
                    None,
                );
                input.push(json!({"role": "user", "content": ""}));
            }
        }
        Role::Assistant => encode_assistant_message(message, path, index, input, ctx),
    }
}

fn flush_user_parts(parts: &mut Vec<Value>, input: &mut Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    let content = match parts.len() {
        1 => match &parts[0] {
            Value::Object(part)
                if part.get("type").and_then(Value::as_str) == Some("input_text")
                    && part.get("prompt_cache_breakpoint").is_none() =>
            {
                part.get("text").cloned().unwrap_or_default()
            }
            _ => Value::Array(std::mem::take(parts)),
        },
        _ => Value::Array(std::mem::take(parts)),
    };
    let mut message = Map::new();
    message.insert("role".into(), Value::String("user".into()));
    message.insert("content".into(), content);
    input.push(Value::Object(message));
}

fn encode_easy_message(role: &str, blocks: &[Block], path: &str, ctx: &mut Ctx<'_>) -> Value {
    let content = match plain_text_content(blocks) {
        Some(text) => Value::String(text.to_owned()),
        None => Value::Array(encode_content_parts(blocks, path, ctx)),
    };
    json!({"role": role, "content": content})
}

fn encode_assistant_message(
    message: &Message,
    path: &str,
    index: usize,
    input: &mut Vec<Value>,
    ctx: &mut Ctx<'_>,
) {
    let mut message_blocks = Vec::new();
    let mut item_index = 0usize;
    for (block_index, block) in message.content.iter().enumerate() {
        let fallback = join_path(&join_path(path, "content"), &block_index.to_string());
        let block_path = block.source_path_or(&fallback);
        match block {
            Block::Text(_) | Block::Refusal(_) => message_blocks.push(block.clone()),
            Block::Thinking(thinking) => {
                flush_assistant_blocks(
                    &mut message_blocks,
                    path,
                    index,
                    &mut item_index,
                    input,
                    ctx,
                );
                input.push(items::encode_reasoning(
                    thinking,
                    synthesized_item_id("rs", index, item_index),
                    block_path,
                    ctx,
                ));
                item_index += 1;
            }
            Block::RedactedThinking(redacted) => {
                flush_assistant_blocks(
                    &mut message_blocks,
                    path,
                    index,
                    &mut item_index,
                    input,
                    ctx,
                );
                input.push(items::redacted_reasoning(
                    &synthesized_item_id("rs", index, item_index),
                    &redacted.data,
                    "completed",
                ));
                item_index += 1;
            }
            Block::ToolUse(tool) => {
                flush_assistant_blocks(
                    &mut message_blocks,
                    path,
                    index,
                    &mut item_index,
                    input,
                    ctx,
                );
                let kind = if tool.custom_input.is_some() {
                    "ctc"
                } else {
                    "fc"
                };
                input.push(items::encode_tool_call(
                    tool,
                    synthesized_item_id(kind, index, item_index),
                    block_path,
                    ctx,
                ));
                item_index += 1;
            }
            other => {
                ctx.losses.dropped(
                    block_path,
                    format!(
                        "this block type cannot appear in a Responses assistant message: {}",
                        other.kind_name()
                    ),
                    None,
                );
            }
        }
    }
    flush_assistant_blocks(
        &mut message_blocks,
        path,
        index,
        &mut item_index,
        input,
        ctx,
    );
}

fn flush_assistant_blocks(
    blocks: &mut Vec<Block>,
    path: &str,
    message_index: usize,
    item_index: &mut usize,
    input: &mut Vec<Value>,
    ctx: &mut Ctx<'_>,
) {
    if blocks.is_empty() {
        return;
    }
    let has_refusal = blocks
        .iter()
        .any(|block| matches!(block, Block::Refusal(_)));
    let content_path = join_path(path, "content");
    if has_refusal {
        input.push(json!({
            "type": "message",
            "id": synthesized_item_id("msg", message_index, *item_index),
            "role": "assistant",
            "status": "completed",
            "content": encode_output_content_parts(blocks, &content_path, ctx)
        }));
    } else {
        input.push(encode_easy_message("assistant", blocks, &content_path, ctx));
    }
    *item_index += 1;
    blocks.clear();
}

fn encode_tool_result(
    result: &ToolResultBlock,
    path: &str,
    custom_calls: &HashSet<String>,
    ctx: &mut Ctx<'_>,
) -> Value {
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
    let kind = if custom_calls.contains(&result.tool_use_id) {
        "custom_tool_call_output"
    } else {
        "function_call_output"
    };
    let output = encode_tool_output(&result.content, &join_path(path, "content"), ctx);
    json!({
        "type": kind,
        "call_id": result.tool_use_id,
        "output": output
    })
}

fn encode_tool(tool: &Tool, fallback_path: &str, ctx: &mut Ctx<'_>) -> Option<(Value, String)> {
    let path = tool.source_path_or(fallback_path);
    match &tool.kind {
        ToolKind::Function => {
            if tool.cache_control.is_some() {
                ctx.losses.dropped(
                    join_path(path, "cache_control"),
                    "Responses tools cannot carry a cache breakpoint",
                    None,
                );
            }
            if tool.marker.is_some() {
                ctx.losses.dropped(
                    join_path(path, "type"),
                    "Anthropic client-tool type marker has no Responses equivalent",
                    None,
                );
            }
            let name = crate::util::sanitize_openai_responses_function_name(
                &tool.name,
                &join_path(path, "name"),
                ctx,
            );
            let parameters = if tool.input_schema.is_object() {
                tool.input_schema.clone()
            } else {
                ctx.losses.invalid(
                    join_path(path, "input_schema"),
                    "Responses function parameters must be a JSON object; an empty object schema was emitted",
                    Some(&tool.input_schema),
                );
                json!({"type": "object"})
            };
            let mut definition = Map::new();
            definition.insert("type".into(), Value::String("function".into()));
            definition.insert("name".into(), Value::String(name.clone()));
            if let Some(description) = &tool.description {
                definition.insert("description".into(), Value::String(description.clone()));
            }
            definition.insert("parameters".into(), parameters);
            // `FunctionTool.strict` is required by the Responses schema. Chat
            // and Anthropic default to non-strict when the field is omitted.
            definition.insert("strict".into(), Value::Bool(tool.strict.unwrap_or(false)));
            Some((Value::Object(definition), name))
        }
        ToolKind::Custom => {
            if tool.cache_control.is_some() {
                ctx.losses.dropped(
                    join_path(path, "cache_control"),
                    "Responses tools cannot carry a cache breakpoint",
                    None,
                );
            }
            let mut definition = Map::new();
            definition.insert("type".into(), Value::String("custom".into()));
            definition.insert("name".into(), Value::String(tool.name.clone()));
            if let Some(description) = &tool.description {
                definition.insert("description".into(), Value::String(description.clone()));
            }
            if let Some(format) = &tool.custom_format {
                definition.insert("format".into(), format.clone());
            }
            Some((Value::Object(definition), tool.name.clone()))
        }
        ToolKind::Server(value) => {
            ctx.losses.dropped(
                path,
                "Anthropic server-side tool definitions have no Responses equivalent",
                Some(value),
            );
            None
        }
    }
}

fn encode_tool_choice(
    choice: &ToolChoice,
    tool_kinds: &HashMap<String, ToolKind>,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    match choice {
        ToolChoice::None => Some(Value::String("none".into())),
        ToolChoice::Auto => (!tool_kinds.is_empty()).then(|| Value::String("auto".into())),
        ToolChoice::Required => {
            if tool_kinds.is_empty() {
                ctx.losses.dropped(
                    "/tool_choice",
                    "Responses `required` tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                None
            } else {
                Some(Value::String("required".into()))
            }
        }
        ToolChoice::AllowedTools { mode, tools } => Some(json!({
            "type": "allowed_tools",
            "mode": mode.as_str(),
            "tools": tools
        })),
        ToolChoice::Specific { name } => {
            if let Some(ToolKind::Custom) = tool_kinds.get(name) {
                return Some(json!({"type": "custom", "name": name}));
            }
            let name = crate::util::sanitize_openai_responses_function_name(
                name,
                "/tool_choice/name",
                ctx,
            );
            if !tool_kinds.contains_key(&name) {
                ctx.losses.dropped(
                    "/tool_choice",
                    "the referenced tool definition was dropped, so the named tool_choice was removed",
                    Some(&Value::String(name)),
                );
                return None;
            }
            Some(json!({"type": "function", "name": name}))
        }
    }
}

fn encode_reasoning(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mut reasoning = Map::new();
    if let Some(effort) = request.reasoning.effort {
        reasoning.insert("effort".into(), Value::String(effort_to_str(effort).into()));
        if request.reasoning.mode.is_some() {
            ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "thinking/type",
                    "reasoning_effort",
                    "reasoning/effort",
                ),
                "Responses only supports a reasoning effort value; the Anthropic thinking mode was dropped",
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
                "Responses has no thinking budget",
                Some(&Value::Number(budget_tokens.into())),
            );
        }
    } else {
        match request.reasoning.mode {
            Some(ReasoningMode::Disabled) => {
                reasoning.insert("effort".into(), Value::String("none".into()));
            }
            Some(ReasoningMode::Enabled { budget_tokens }) => {
                ctx.losses.dropped(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/type",
                        "reasoning_effort",
                        "reasoning/effort",
                    ),
                    "Responses has no explicit enabled-thinking mode",
                    None,
                );
                ctx.losses.dropped(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/budget_tokens",
                        "reasoning_effort",
                        "reasoning/effort",
                    ),
                    "Responses has no thinking budget",
                    Some(&Value::Number(budget_tokens.into())),
                );
            }
            Some(ReasoningMode::Adaptive) => {
                ctx.losses.dropped(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/type",
                        "reasoning_effort",
                        "reasoning/effort",
                    ),
                    "Responses has no adaptive thinking mode",
                    None,
                );
            }
            Some(ReasoningMode::BetweenTools) => {
                ctx.losses.dropped(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/type",
                        "reasoning_effort",
                        "reasoning/effort",
                    ),
                    "Responses has no `between_tools` thinking mode",
                    None,
                );
            }
            None => {}
        }
    }
    if let Some(display) = &request.reasoning.display {
        match display.as_str() {
            "summarized" => {
                reasoning.insert("summary".into(), Value::String("auto".into()));
                ctx.losses.approximated(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/display",
                        "reasoning_effort",
                        "reasoning/summary",
                    ),
                    "Anthropic thinking display `summarized` mapped to Responses reasoning summary `auto`",
                    None,
                );
            }
            "omitted" => {
                ctx.losses.approximated(
                    crate::util::source_path(
                        ctx.from,
                        "thinking/display",
                        "reasoning_effort",
                        "reasoning/summary",
                    ),
                    "Anthropic thinking display `omitted` has no Responses equivalent; no summary is requested",
                    None,
                );
            }
            other => ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "thinking/display",
                    "reasoning_effort",
                    "reasoning/summary",
                ),
                format!("unknown Anthropic thinking display `{other}`"),
                None,
            ),
        }
    }
    if !reasoning.is_empty() {
        map.insert("reasoning".into(), Value::Object(reasoning));
    }
}

fn encode_text_config(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mut text = Map::new();
    if let Some(format) = &request.output_format {
        let path = crate::util::source_path(
            ctx.from,
            "output_config/format",
            "response_format",
            "text/format",
        );
        text.insert("format".into(), encode_text_format(format, &path, ctx));
    }
    if let Some(verbosity) = request.verbosity {
        let value = match verbosity {
            Verbosity::Low => "low",
            Verbosity::Medium => "medium",
            Verbosity::High => "high",
        };
        text.insert("verbosity".into(), Value::String(value.into()));
    }
    if !text.is_empty() {
        map.insert("text".into(), Value::Object(text));
    }
}

fn encode_text_format(format: &OutputFormat, path: &str, ctx: &mut Ctx<'_>) -> Value {
    match format {
        OutputFormat::JsonObject => json!({"type": "json_object"}),
        OutputFormat::JsonSchema {
            name,
            description,
            schema,
            strict,
        } => {
            let name = match name {
                Some(name) => match crate::util::sanitized_openai_function_name(name) {
                    Some(sanitized) => {
                        ctx.losses.approximated(
                            join_path(path, "name"),
                            "JSON schema name is not valid for Responses; a deterministic sanitized name was synthesized",
                            Some(&Value::String(name.clone())),
                        );
                        sanitized
                    }
                    None => name.clone(),
                },
                None => {
                    ctx.losses.synthesized(
                        join_path(path, "name"),
                        "Responses JSON schema requires a name; `structured_output` was synthesized",
                        None,
                    );
                    "structured_output".into()
                }
            };
            let mut definition = Map::new();
            definition.insert("type".into(), Value::String("json_schema".into()));
            definition.insert("name".into(), Value::String(name));
            if let Some(description) = description {
                definition.insert("description".into(), Value::String(description.clone()));
            }
            definition.insert("schema".into(), schema.clone());
            let strict = match strict {
                Some(strict) => *strict,
                // Chat Completions defaults to non-strict; Anthropic
                // structured outputs always enforce the schema.
                None => ctx.from == crate::Format::AnthropicMessages,
            };
            definition.insert("strict".into(), Value::Bool(strict));
            Value::Object(definition)
        }
    }
}

fn synthesized_item_id(kind: &str, message_index: usize, item_index: usize) -> String {
    format!("{kind}_{message_index}_{item_index}")
}
