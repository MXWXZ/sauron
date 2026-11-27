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
        Ctx, as_array, as_object, get_array, get_bool, get_number, get_object, get_string, get_u64,
        join_path, json_number, required_string, type_name,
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
    let mut request = decode_settings(map, ctx)?;
    decode_instructions(map, &mut request, ctx)?;

    if let Some(input) = map.get("input").filter(|value| !value.is_null()) {
        decode_input(input, &mut request, ctx)?;
    }
    relocate_tool_results(&mut request, ctx);
    repair_missing_tool_results(&mut request, ctx);

    decode_tools(map, &mut request, ctx)?;
    request.parallel_tool_calls = get_bool(map, "parallel_tool_calls", "", ctx)?;

    if let Some(reasoning) = get_object(map, "reasoning", "", ctx)? {
        decode_reasoning(reasoning, &mut request, "/reasoning", ctx)?;
    }
    if let Some(text) = get_object(map, "text", "", ctx)? {
        decode_text_config(text, &mut request, "/text", ctx)?;
    }

    decode_identity(map, &mut request, ctx)?;
    decode_cache(map, &mut request, ctx)?;
    crate::convert::apply_openai_cache_ttl(&mut request);

    decode_service_tier(map, &mut request, ctx)?;
    decode_stream_options(map, &mut request, ctx)?;
    decode_include(map, &mut request, ctx)?;
    decode_unsupported(map, &mut request, ctx);

    ctx.unknown_fields(map, REQUEST_KEYS, "");
    Ok(request)
}

fn decode_settings(map: &Map<String, Value>, ctx: &mut Ctx<'_>) -> Result<Request, Error> {
    let mut request = Request {
        model: required_string(map, "model", "", ctx)?,
        max_tokens: get_u64(map, "max_output_tokens", "", ctx)?,
        stream: get_bool(map, "stream", "", ctx)?.unwrap_or(false),
        temperature: get_number(map, "temperature", "", ctx)?,
        top_p: get_number(map, "top_p", "", ctx)?,
        ..Request::default()
    };
    if request.max_tokens.is_some() {
        request.max_tokens_source_path = "/max_output_tokens".into();
    }
    if let Some(max_tokens) = request.max_tokens
        && max_tokens < 16
    {
        return Err(ctx.invalid(
            "/max_output_tokens",
            "max_output_tokens must be at least 16",
        ));
    }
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
    Ok(request)
}

fn decode_instructions(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    match map.get("instructions").filter(|value| !value.is_null()) {
        Some(Value::String(instructions)) => {
            request.system.push(TextBlock {
                text: instructions.clone(),
                cache_control: None,
                citations: Vec::new(),
                annotations: Vec::new(),
                annotations_path: String::new(),
                logprobs: Vec::new(),
                logprobs_path: String::new(),
                source_path: "/instructions".into(),
            });
        }
        Some(Value::Array(items)) => {
            // The create endpoint also documents an InputItemList form.
            let mut leading_system = true;
            let mut saw_system_item = false;
            let mut saw_developer_item = false;
            for (index, item) in items.iter().enumerate() {
                let path = format!("/instructions/{index}");
                match item {
                    Value::String(text) => {
                        if saw_developer_item {
                            ctx.losses.reordered(
                                "/instructions",
                                "instruction items were split into a system prompt and messages; the original order was changed",
                            );
                        }
                        saw_system_item = true;
                        request.system.push(TextBlock {
                            text: text.clone(),
                            cache_control: None,
                            citations: Vec::new(),
                            annotations: Vec::new(),
                            annotations_path: String::new(),
                            logprobs: Vec::new(),
                            logprobs_path: String::new(),
                            source_path: path,
                        });
                    }
                    Value::Object(object) => {
                        let mut item = item.clone();
                        let role = object
                            .get("role")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if role == "developer" {
                            if saw_system_item {
                                ctx.losses.reordered(
                                    &path,
                                    "instruction items were split into a system prompt and messages; the original order was changed",
                                );
                            }
                            saw_developer_item = true;
                        } else {
                            if saw_developer_item {
                                ctx.losses.reordered(
                                    &path,
                                    "instruction items were split into a system prompt and messages; the original order was changed",
                                );
                            }
                            saw_system_item = true;
                        }
                        if object.get("role").is_some() && !matches!(role, "system" | "developer") {
                            ctx.losses.approximated(
                                join_path(&path, "role"),
                                "instruction items are mapped to system messages",
                                Some(&Value::String(role.to_owned())),
                            );
                            if let Some(map) = item.as_object_mut() {
                                map.insert("role".into(), Value::String("system".into()));
                            }
                        }
                        decode_input_item(&item, &path, &mut leading_system, request, ctx)?;
                    }
                    other => ctx.losses.invalid(
                        &path,
                        "instruction items must be strings or message objects",
                        Some(other),
                    ),
                }
            }
        }
        Some(other) => {
            return Err(ctx.invalid(
                "/instructions",
                format!("expected string or array, found {}", type_name(other)),
            ));
        }
        None => {}
    }
    Ok(())
}

fn decode_tools(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(tools) = get_array(map, "tools", "", ctx)? {
        for (index, tool) in tools.iter().enumerate() {
            let path = format!("/tools/{index}");
            let kind = tool
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("function");
            if matches!(
                kind,
                "web_search"
                    | "web_search_2025_08_26"
                    | "web_search_preview"
                    | "web_search_preview_2025_03_11"
            ) {
                if request.web_search_tool.is_some() {
                    ctx.losses.dropped(
                        &path,
                        "duplicate hosted web-search tool; only the first one was kept",
                        Some(tool),
                    );
                } else {
                    request.web_search_tool = Some(crate::ir::WebSearchTool {
                        value: tool.clone(),
                        source_path: path,
                    });
                }
                continue;
            }
            request.tools.extend(decode_tool(tool, &path, ctx)?);
        }
    }
    if let Some(choice) = map.get("tool_choice").filter(|value| !value.is_null()) {
        request.tool_choice = decode_tool_choice(choice, "/tool_choice", ctx)?;
    }
    let ambiguous = dedupe_tool_names(&mut request.tools, ctx);
    qualify_tool_choice(&mut request.tool_choice, &request.tools, ctx);
    if let Some(ToolChoice::Specific { name }) = &request.tool_choice
        && ambiguous.contains(name)
    {
        ctx.losses.dropped(
            "/tool_choice",
            format!(
                "tool name `{name}` is ambiguous after namespace flattening; the forced choice was removed"
            ),
            Some(&Value::String(name.clone())),
        );
        request.tool_choice = None;
    }
    for message in &request.messages {
        for block in &message.content {
            if let Block::ToolUse(tool) = block
                && ambiguous.contains(&tool.name)
            {
                ctx.losses.approximated(
                    &tool.source_path,
                    format!(
                        "tool name `{}` is ambiguous after namespace flattening; the call cannot be attributed to a single definition",
                        tool.name
                    ),
                    Some(&Value::String(tool.name.clone())),
                );
            }
        }
    }
    Ok(())
}

fn decode_service_tier(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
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
    Ok(())
}

fn decode_stream_options(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if let Some(options) = get_object(map, "stream_options", "", ctx)? {
        request.include_obfuscation =
            get_bool(options, "include_obfuscation", "/stream_options", ctx)?;
        ctx.unknown_fields(options, &["include_obfuscation"], "/stream_options");
    }
    Ok(())
}

fn decode_include(
    map: &Map<String, Value>,
    request: &mut Request,
    ctx: &mut Ctx<'_>,
) -> Result<(), Error> {
    if map.get("include").is_some_and(|value| !value.is_null()) {
        let items = get_array(map, "include", "", ctx)?;
        if let Some(items) = items {
            for (index, item) in items.iter().enumerate() {
                let path = join_path("/include", &index.to_string());
                match item.as_str() {
                    Some(entry) => request.include.push(entry.to_owned()),
                    None => ctx.losses.invalid(
                        &path,
                        "Responses `include` entries must be strings",
                        Some(item),
                    ),
                }
            }
        }
        // Responses requests logprobs through `include`; Chat Completions uses
        // the `logprobs` request field. Preserve the intent in the IR so the
        // target encoder can realize it.
        if request
            .include
            .iter()
            .any(|entry| entry == "message.output_text.logprobs")
        {
            request.logprobs = Some(true);
        }
    }
    Ok(())
}

fn decode_unsupported(map: &Map<String, Value>, request: &mut Request, ctx: &mut Ctx<'_>) {
    for field in [
        "previous_response_id",
        "conversation",
        "background",
        "background_options",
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

/// Append assistant content to the immediately preceding assistant turn, since
/// Responses splits one turn into several items that Chat and Anthropic require
/// in a single message.
fn push_assistant_blocks(messages: &mut Vec<Message>, blocks: Vec<Block>, path: &str) {
    if let Some(last) = messages.last_mut()
        && last.role == Role::Assistant
    {
        last.content.extend(blocks);
        return;
    }
    messages.push(Message {
        role: Role::Assistant,
        content: blocks,
        name: None,
        source_path: path.to_owned(),
    });
}

/// Append a tool call to the preceding assistant turn, keeping parallel calls
/// together.
fn push_tool_use(messages: &mut Vec<Message>, block: Block, path: &str) {
    push_assistant_blocks(messages, vec![block], path);
}

/// Append a tool result to the preceding result-only user turn, keeping
/// parallel results together.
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

/// Move tool results next to the call they answer, since Chat and Anthropic
/// require the result to immediately follow the assistant turn. This also
/// prevents the missing-result repair from synthesizing a duplicate when the
/// real result appears later.
fn relocate_tool_results(request: &mut Request, ctx: &mut Ctx<'_>) {
    let mut owners = HashMap::new();
    for (index, message) in request.messages.iter().enumerate() {
        if message.role != Role::Assistant {
            continue;
        }
        for block in &message.content {
            if let Block::ToolUse(tool) = block {
                owners.insert(tool.id.clone(), index);
            }
        }
    }
    if owners.is_empty() {
        return;
    }
    let mut extras: HashMap<usize, Vec<Block>> = HashMap::new();
    let mut moved = HashSet::new();
    let mut seen_results = HashSet::new();
    for (index, message) in request.messages.iter().enumerate() {
        if message.role != Role::User {
            continue;
        }
        for (position, block) in message.content.iter().enumerate() {
            let Block::ToolResult(result) = block else {
                continue;
            };
            let Some(&owner) = owners.get(&result.tool_use_id) else {
                continue;
            };
            // Only the first result for a call is authoritative; duplicates
            // are left for orphan handling.
            if !seen_results.insert(result.tool_use_id.clone()) {
                continue;
            }
            // Already in the user message immediately after the call.
            if index == owner + 1 {
                continue;
            }
            // Do not move a result across a later assistant turn (and leave
            // pathological results that precede their call alone).
            if index < owner + 1
                || request.messages[owner + 1..index]
                    .iter()
                    .any(|message| message.role == Role::Assistant)
            {
                continue;
            }
            moved.insert((index, position));
            extras
                .entry(owner)
                .or_default()
                .push(Block::ToolResult(result.clone()));
            ctx.losses.reordered(
                result.source_path_or("/input"),
                "tool_result was moved to immediately follow the tool call it answers",
            );
        }
    }
    if moved.is_empty() {
        return;
    }
    let mut rebuilt = Vec::with_capacity(request.messages.len() + extras.len());
    for (index, mut message) in std::mem::take(&mut request.messages)
        .into_iter()
        .enumerate()
    {
        let original_len = message.content.len();
        let mut position = 0usize;
        message.content.retain(|_| {
            let keep = !moved.contains(&(index, position));
            position += 1;
            keep
        });
        let all_moved = original_len > 0 && message.content.is_empty();
        if !all_moved {
            rebuilt.push(message);
        }
        if let Some(blocks) = extras.remove(&index) {
            rebuilt.push(Message {
                role: Role::User,
                content: blocks,
                name: None,
                source_path: String::new(),
            });
        }
    }
    request.messages = rebuilt;
}

/// Synthesize an error result for assistant tool calls without one, instead of
/// emitting a request the target protocols reject.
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
    if matches!(
        kind.as_str(),
        "message"
            | "function_call"
            | "custom_tool_call"
            | "function_call_output"
            | "custom_tool_call_output"
            | "reasoning"
    ) && let Some(id) = map.get("id").filter(|id| !id.is_null())
    {
        ctx.losses.dropped(
            join_path(path, "id"),
            format!(
                "Responses input item id has no representation in {}",
                ctx.to
            ),
            Some(id),
        );
    }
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
                    push_assistant_blocks(&mut request.messages, blocks, path);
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
            if let Some(block) = decode_tool_output_item(map, path, ctx)? {
                push_tool_result(&mut request.messages, block, path);
            }
        }
        "reasoning" => {
            *leading_system = false;
            if let Some(block) = decode_reasoning_item(map, path, ctx)? {
                push_assistant_blocks(&mut request.messages, vec![block], path);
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
    let mut name = required_string(map, "name", path, ctx)?;
    if let Some(namespace) = map.get("namespace").filter(|value| !value.is_null()) {
        match namespace.as_str() {
            Some(namespace) => {
                ctx.losses.approximated(
                    join_path(path, "namespace"),
                    "tool call namespace was folded into the tool name for a target without namespaces",
                    Some(&Value::String(namespace.to_owned())),
                );
                name = format!("{namespace}__{name}");
            }
            None => ctx.losses.dropped(
                join_path(path, "namespace"),
                "tool call `namespace` must be a string",
                Some(namespace),
            ),
        }
    }
    let caller = match map.get("caller").filter(|value| !value.is_null()) {
        Some(value @ Value::Object(object))
            if object.get("type").and_then(Value::as_str) == Some("direct") =>
        {
            Some(value.clone())
        }
        Some(value) => {
            ctx.losses.dropped(
                join_path(path, "caller"),
                "only direct tool callers are shared by the target protocols",
                Some(value),
            );
            None
        }
        None => None,
    };
    ctx.unknown_fields(map, INPUT_ITEM_KEYS, path);
    if kind == "custom_tool_call" {
        let raw_input = get_string(map, "input", path, ctx)?.unwrap_or_default();
        Ok(Block::ToolUse(ToolUseBlock {
            id,
            name,
            input: json!({"input": raw_input}),
            raw_arguments: None,
            custom_input: Some(raw_input),
            cache_control: None,
            caller,
            toolset_name: None,
            source_path: path.to_owned(),
        }))
    } else {
        let arguments = get_string(map, "arguments", path, ctx)?.unwrap_or_default();
        let input =
            crate::util::decode_tool_arguments(&arguments, &join_path(path, "arguments"), ctx);
        Ok(Block::ToolUse(ToolUseBlock {
            id,
            name,
            raw_arguments: Some(arguments.clone()),
            input,
            custom_input: None,
            cache_control: None,
            caller,
            toolset_name: None,
            source_path: path.to_owned(),
        }))
    }
}

pub(crate) fn decode_tool_output_item(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let Some(tool_use_id) = get_string(map, "call_id", path, ctx)? else {
        // `call_id` is optional in the Responses schema, but both target
        // protocols need an id to attach the output to a tool call.
        ctx.losses.dropped(
            path,
            "tool output has no `call_id`; it cannot be attached to a tool call and was dropped",
            Some(&Value::Object(map.clone())),
        );
        return Ok(None);
    };
    if tool_use_id.is_empty() {
        ctx.losses.dropped(
            join_path(path, "call_id"),
            "tool output has an empty `call_id`; it cannot be attached to a tool call and was dropped",
            None,
        );
        return Ok(None);
    }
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
    Ok(Some(Block::ToolResult(ToolResultBlock {
        tool_use_id,
        content,
        is_error: None,
        cache_control: None,
        toolset_name: None,
        source_path: path.to_owned(),
    })))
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
    if text.len() > 1 {
        ctx.losses.approximated(
            join_path(path, field),
            "multiple Responses reasoning parts were joined with newlines; part boundaries were lost",
            None,
        );
    }
    Ok(text.join("\n"))
}

fn decode_tool(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Vec<Tool>, Error> {
    let map = as_object(value, path, ctx)?;
    let defer_loading = get_bool(map, "defer_loading", path, ctx)?;
    let allowed_callers = crate::convert::decode_allowed_callers(map, path, ctx)?;
    let kind = get_string(map, "type", path, ctx)?.unwrap_or_else(|| "function".into());
    let tools = match kind.as_str() {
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
            for field in ["async", "output_schema"] {
                if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
                    ctx.losses.dropped(
                        join_path(path, field),
                        format!("Responses function tool field `{field}` has no target equivalent"),
                        Some(value),
                    );
                }
            }
            ctx.unknown_fields(map, FUNCTION_TOOL_KEYS, path);
            vec![Tool {
                name,
                description,
                input_schema,
                strict,
                cache_control: None,
                kind: ToolKind::Function,
                custom_format: None,
                source_path: path.to_owned(),
                marker: None,
                defer_loading,
                allowed_callers,
            }]
        }
        "custom" => {
            let name = required_string(map, "name", path, ctx)?;
            let description = get_string(map, "description", path, ctx)?;
            let custom_format = map.get("format").filter(|value| !value.is_null()).cloned();
            if let Some(format) = &custom_format {
                as_object(format, &join_path(path, "format"), ctx)?;
            }
            if let Some(value) = map.get("async").filter(|value| !value.is_null()) {
                ctx.losses.dropped(
                    join_path(path, "async"),
                    "Responses custom tool field `async` has no target equivalent",
                    Some(value),
                );
            }
            ctx.unknown_fields(map, CUSTOM_TOOL_KEYS, path);
            vec![Tool {
                name,
                description,
                input_schema: Value::Object(Map::new()),
                strict: None,
                cache_control: None,
                kind: ToolKind::Custom,
                custom_format,
                source_path: path.to_owned(),
                marker: None,
                defer_loading,
                allowed_callers,
            }]
        }
        "namespace" => {
            let name = required_string(map, "name", path, ctx)?;
            let tools_path = join_path(path, "tools");
            let mut tools = Vec::new();
            match map.get("tools") {
                Some(Value::Array(items)) => {
                    for (index, item) in items.iter().enumerate() {
                        let mut decoded =
                            decode_tool(item, &join_path(&tools_path, &index.to_string()), ctx)?;
                        // Flattening must keep same-named tools from different
                        // namespaces distinguishable on targets without a
                        // namespace concept.
                        for tool in &mut decoded {
                            tool.name = format!("{name}__{}", tool.name);
                        }
                        tools.extend(decoded);
                    }
                }
                Some(value) => {
                    ctx.losses.invalid(
                        &tools_path,
                        "Responses namespace `tools` must be an array",
                        Some(value),
                    );
                }
                None => {
                    ctx.losses.invalid(
                        &tools_path,
                        "Responses namespace is missing its `tools` array",
                        None,
                    );
                }
            }
            ctx.unknown_fields(map, &["type", "name", "description", "tools"], path);
            ctx.losses.approximated(
                path,
                format!(
                    "Responses namespace `{name}` was flattened; the namespace grouping and description are lost"
                ),
                None,
            );
            tools
        }
        other => {
            ctx.losses.dropped(
                path,
                format!("Responses built-in tool type `{other}` has no target representation"),
                Some(value),
            );
            Vec::new()
        }
    };
    Ok(tools)
}

/// Drop duplicate tool names produced by namespace flattening. Returns the
/// ambiguous names so calls and forced choices can be reported.
fn dedupe_tool_names(
    tools: &mut Vec<Tool>,
    ctx: &mut Ctx<'_>,
) -> std::collections::HashSet<String> {
    let mut seen = std::collections::HashSet::new();
    let mut ambiguous = std::collections::HashSet::new();
    tools.retain(|tool| {
        if seen.insert(tool.name.clone()) {
            true
        } else {
            ambiguous.insert(tool.name.clone());
            ctx.losses.dropped(
                tool.source_path_or("/tools"),
                format!(
                    "tool name `{}` is not unique after namespace flattening; the duplicate definition was dropped",
                    tool.name
                ),
                Some(&Value::String(tool.name.clone())),
            );
            false
        }
    });
    ambiguous
}

/// Resolve a bare tool reference to a flattened namespace tool name.
enum QualifiedName {
    Exact,
    Unique(String),
    Ambiguous,
    Missing,
}

fn qualified_name(name: &str, tools: &[Tool]) -> QualifiedName {
    if tools.iter().any(|tool| tool.name == name) {
        return QualifiedName::Exact;
    }
    let suffix = format!("__{name}");
    let matches: Vec<&Tool> = tools
        .iter()
        .filter(|tool| tool.name.ends_with(&suffix))
        .collect();
    match matches.as_slice() {
        [tool] => QualifiedName::Unique(tool.name.clone()),
        [] => QualifiedName::Missing,
        _ => QualifiedName::Ambiguous,
    }
}

/// Rewrite tool-choice references to the qualified names of flattened
/// namespace tools when the bare name is unambiguous.
fn qualify_tool_choice(choice: &mut Option<ToolChoice>, tools: &[Tool], ctx: &mut Ctx<'_>) {
    match choice.as_mut() {
        Some(ToolChoice::Specific { name }) => match qualified_name(name, tools) {
            QualifiedName::Unique(qualified) => *name = qualified,
            QualifiedName::Ambiguous => {
                let name = std::mem::take(name);
                ctx.losses.dropped(
                    "/tool_choice",
                    format!(
                        "tool choice name `{name}` is ambiguous across namespaces; the forced choice was removed"
                    ),
                    Some(&Value::String(name)),
                );
                *choice = None;
            }
            QualifiedName::Exact | QualifiedName::Missing => {}
        },
        Some(ToolChoice::AllowedTools { tools: entries, .. }) => {
            let mut kept = Vec::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                let mut entry = entry.clone();
                if let Some(name) = entry.get("name").and_then(Value::as_str).map(str::to_owned) {
                    match qualified_name(&name, tools) {
                        QualifiedName::Unique(qualified) => {
                            entry["name"] = Value::String(qualified);
                        }
                        QualifiedName::Ambiguous => {
                            ctx.losses.dropped(
                                format!("/tool_choice/tools/{index}"),
                                format!(
                                    "allowed tool name `{name}` is ambiguous across namespaces; the entry was removed"
                                ),
                                Some(&entry),
                            );
                            continue;
                        }
                        QualifiedName::Exact | QualifiedName::Missing => {}
                    }
                }
                kept.push(entry);
            }
            *entries = kept;
        }
        None | Some(_) => {}
    }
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
        "web_search"
        | "web_search_2025_08_26"
        | "web_search_preview"
        | "web_search_preview_2025_03_11" => Some(ToolChoice::Hosted {
            name: "web_search".into(),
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
    let mut summary_key = "summary";
    if summary.is_none()
        && let Some(value) = get_string(map, "generate_summary", path, ctx)?
    {
        ctx.losses.approximated(
            join_path(path, "generate_summary"),
            "deprecated `generate_summary` mapped to `summary`",
            None,
        );
        summary = Some(value);
        summary_key = "generate_summary";
    }
    if let Some(summary) = summary {
        let summary_path = join_path(path, summary_key);
        let summary_value = map.get(summary_key);
        match summary.as_str() {
            "auto" | "concise" | "detailed" => {
                ctx.losses.dropped(
                    summary_path,
                    format!(
                        "Responses reasoning summary `{summary}` has no representation in the target protocol"
                    ),
                    summary_value,
                );
            }
            other => ctx.losses.dropped(
                summary_path,
                format!("unknown Responses reasoning summary `{other}`"),
                summary_value,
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
            "text" => {
                ctx.unknown_fields(format, &["type"], &format_path);
                None
            }
            "json_object" => {
                ctx.unknown_fields(format, &["type"], &format_path);
                Some(OutputFormat::JsonObject)
            }
            "json_schema" => {
                let name = get_string(format, "name", &format_path, ctx)?;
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
    let store = get_bool(map, "store", "", ctx)?;
    request.store = Some(store.unwrap_or(true));
    if store.is_some() {
        request.store_source_path = "/store".into();
    }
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
            request.metadata_user_id_path = "/user".into();
        }
        (Some(user), None) => {
            request.metadata_user_id = Some(user);
            request.metadata_user_id_path = "/user".into();
        }
        (None, Some(metadata)) => {
            request.metadata_user_id = Some(metadata);
            request.metadata_user_id_path = "/metadata/user_id".into();
        }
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
        let prewarm = options.get("prewarm").and_then(Value::as_bool) == Some(true);
        if prewarm {
            request.prewarm = true;
        }
        if let Some(value) = options.get("comparison_response_id") {
            let response_id = match value {
                Value::Null => None,
                Value::String(id) => Some(id.clone()),
                other => {
                    ctx.losses.invalid(
                        "/prompt_cache_options/comparison_response_id",
                        "`comparison_response_id` must be a string or null",
                        Some(other),
                    );
                    None
                }
            };
            request.cache_comparison = Some(crate::ir::CacheComparison {
                response_id,
                source_path: "/prompt_cache_options/comparison_response_id".into(),
            });
        }
        // A `prompt_cache_options` object that only restates the documented
        // defaults is equivalent to omitting the field. Prewarm and the
        // comparison id are carried by their own IR fields, but prewarm still
        // needs a synthesized breakpoint on targets that require one.
        if mode == Some(crate::ir::PromptCacheMode::Explicit) || ttl.is_some() || prewarm {
            request.prompt_cache_options = Some(crate::ir::PromptCacheOptions { mode, ttl });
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

/// Responses `call_id` values are limited to 64 characters. Rewrite calls and
/// their outputs through one map so the pair stays consistent, reporting every
/// rewritten id.
fn normalize_call_ids(request: &mut Request, ctx: &mut Ctx<'_>) {
    let mut mapping: HashMap<String, String> = HashMap::new();
    for message in &request.messages {
        for block in &message.content {
            if let Block::ToolUse(tool) = block {
                let source = if tool.source_path.is_empty() {
                    "/messages"
                } else {
                    &tool.source_path
                };
                let path = join_path(
                    source,
                    crate::util::source_field(ctx.from, "id", "id", "call_id"),
                );
                let sanitized =
                    crate::util::sanitize_openai_responses_call_id(&tool.id, &path, ctx);
                mapping.entry(tool.id.clone()).or_insert(sanitized);
            }
        }
    }
    for message in &mut request.messages {
        for block in &mut message.content {
            match block {
                Block::ToolUse(tool) => {
                    if let Some(sanitized) = mapping.get(&tool.id) {
                        tool.id = sanitized.clone();
                    }
                }
                Block::ToolResult(result) => {
                    if let Some(sanitized) = mapping.get(&result.tool_use_id) {
                        result.tool_use_id = sanitized.clone();
                    } else {
                        let path = join_path(
                            result.source_path_or("/messages"),
                            crate::util::source_field(
                                ctx.from,
                                "tool_use_id",
                                "tool_call_id",
                                "call_id",
                            ),
                        );
                        let sanitized = crate::util::sanitize_openai_responses_call_id(
                            &result.tool_use_id,
                            &path,
                            ctx,
                        );
                        mapping.insert(result.tool_use_id.clone(), sanitized.clone());
                        result.tool_use_id = sanitized;
                    }
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn encode(request: &Request, ctx: &mut Ctx<'_>) -> Result<Value, Error> {
    let mut owned = request.clone();
    normalize_call_ids(&mut owned, ctx);
    let request = &owned;
    let mut map = Map::new();
    map.insert("model".into(), Value::String(request.model.clone()));
    if request.prefill {
        let path = request
            .messages
            .last()
            .map(|message| message.source_path_or("/messages"))
            .unwrap_or("/messages");
        ctx.losses.approximated(
            path,
            format!(
                "Anthropic final assistant message is a response prefill; {} has no prefill semantics",
                ctx.to
            ),
            None,
        );
    }

    encode_instructions(request, &mut map, ctx);
    encode_limits(request, &mut map, ctx);
    encode_tools(request, &mut map, ctx);
    encode_reasoning(request, &mut map, ctx);
    encode_text_config(request, &mut map, ctx);
    encode_metadata(request, &mut map);
    encode_logprobs(request, &mut map, ctx);
    encode_service_tier(request, &mut map, ctx);
    encode_cache_options(request, &mut map, ctx);

    Ok(Value::Object(map))
}

fn encode_instructions(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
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

    let mut normalized_messages = request.messages.clone();
    crate::convert::drop_orphan_tool_results(&mut normalized_messages, ctx);
    let custom_calls = custom_call_ids(&normalized_messages);
    for (index, message) in normalized_messages.iter().enumerate() {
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
}

fn encode_limits(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if let Some(max_tokens) = request.max_tokens {
        if max_tokens < 16 {
            let path = if request.max_tokens_source_path.is_empty() {
                "/max_output_tokens"
            } else {
                &request.max_tokens_source_path
            };
            ctx.losses.approximated(
                path,
                "Responses requires at least 16 output tokens; the limit was raised to 16",
                Some(&Value::Number(max_tokens.into())),
            );
            map.insert("max_output_tokens".into(), Value::Number(16.into()));
        } else {
            map.insert("max_output_tokens".into(), Value::Number(max_tokens.into()));
        }
    }
    if let Some(temperature) = &request.temperature {
        let value = temperature.as_f64().unwrap_or(1.0);
        if !(0.0..=2.0).contains(&value) {
            ctx.losses.approximated(
                "/temperature",
                "temperature was clamped to the Responses range 0..=2",
                None,
            );
            map.insert("temperature".into(), json_number(value.clamp(0.0, 2.0)));
        } else {
            map.insert("temperature".into(), Value::Number(temperature.clone()));
        }
    }
    if let Some(top_p) = &request.top_p {
        let value = top_p.as_f64().unwrap_or(1.0);
        if !(0.0..=1.0).contains(&value) {
            ctx.losses.approximated(
                "/top_p",
                "top_p was clamped to the Responses range 0..=1",
                None,
            );
            map.insert("top_p".into(), json_number(value.clamp(0.0, 1.0)));
        } else {
            map.insert("top_p".into(), Value::Number(top_p.clone()));
        }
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
}

fn encode_tools(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mut tool_kinds = HashMap::new();
    let mut encoded_tools = Vec::new();
    let mut emitted_names = HashSet::new();
    for (index, tool) in request.tools.iter().enumerate() {
        let fallback = format!("/tools/{index}");
        if let Some((value, name)) = encode_tool(tool, &fallback, ctx) {
            if !emitted_names.insert(name.clone()) {
                ctx.losses.dropped(
                    tool.source_path_or(&fallback),
                    format!(
                        "duplicate tool name `{name}`; OpenAI Responses requires unique tool names, so this definition was dropped"
                    ),
                    Some(&value),
                );
                continue;
            }
            tool_kinds.insert(name, tool.kind.clone());
            encoded_tools.push(value);
        }
    }
    if let Some(web) = &request.web_search_tool {
        if emitted_names.contains("web_search") {
            ctx.losses.dropped(
                &web.source_path,
                "hosted web-search tool was dropped because a client tool named `web_search` is also present; OpenAI Responses tool names must be unique",
                Some(&web.value),
            );
        } else {
            emitted_names.insert("web_search".into());
            let mut value = web.value.clone();
            if let Some(map) = value.as_object_mut()
                && map
                    .get("user_location")
                    .is_none_or(serde_json::Value::is_null)
            {
                // Responses defaults an omitted location to the United States,
                // while the OpenAI Chat and Anthropic sources have no implicit
                // location. The documented type-only form opts out of the US
                // fallback.
                map.insert("user_location".into(), json!({"type": "approximate"}));
            }
            encoded_tools.push(value);
        }
    }
    if !encoded_tools.is_empty() {
        map.insert("tools".into(), Value::Array(encoded_tools));
    }
    if let Some(choice) = &request.tool_choice
        && let Some(choice) = encode_tool_choice(
            choice,
            &tool_kinds,
            request.web_search_tool.is_some(),
            request.tool_choice_path(),
            ctx,
        )
    {
        map.insert("tool_choice".into(), choice);
    }
    if let Some(parallel) = request.parallel_tool_calls {
        map.insert("parallel_tool_calls".into(), Value::Bool(parallel));
    }
}

fn encode_metadata(request: &Request, map: &mut Map<String, Value>) {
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
}

fn encode_service_tier(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    if request.speed == Some(crate::ir::Speed::Fast) && ctx.from == crate::Format::AnthropicMessages
    {
        map.insert("service_tier".into(), Value::String("fast".into()));
        if request
            .service_tier
            .is_some_and(|tier| tier != crate::ir::ServiceTier::Auto)
        {
            ctx.losses.dropped(
                "/service_tier",
                "OpenAI has a single service-tier field; the Anthropic service tier was dropped in favor of `speed: fast`",
                None,
            );
        }
    } else if let Some(tier) = request.service_tier {
        map.insert(
            "service_tier".into(),
            Value::String(service_tier_to_openai_request(tier, "/service_tier", ctx).into()),
        );
    } else if request.speed == Some(crate::ir::Speed::Standard) {
        map.insert("service_tier".into(), Value::String("default".into()));
    }
}

fn encode_cache_options(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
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
            } else if ctx.from == crate::Format::AnthropicMessages {
                ctx.losses.approximated(
                    &cache_path,
                    "Anthropic cache breakpoints default to 5m; Responses prompt_cache_options defaults to 30m",
                    None,
                );
            }
            map.insert("prompt_cache_options".into(), Value::Object(options));
            ctx.losses.approximated(
                &cache_path,
                "Anthropic top-level cache_control mapped to an OpenAI implicit prompt cache option",
                None,
            );
        }
    }

    if ctx.from == crate::Format::AnthropicMessages && request.cache_breakpoint_count() >= 4 {
        match map
            .get_mut("prompt_cache_options")
            .and_then(Value::as_object_mut)
        {
            Some(options) => {
                if options.get("mode").and_then(Value::as_str) == Some("implicit") {
                    options.insert("mode".into(), Value::String("explicit".into()));
                }
            }
            None => {
                map.insert("prompt_cache_options".into(), json!({"mode": "explicit"}));
            }
        }
    }

    if request.prewarm {
        match map
            .get_mut("prompt_cache_options")
            .and_then(Value::as_object_mut)
        {
            Some(options) => {
                options.insert("prewarm".into(), Value::Bool(true));
            }
            None => {
                map.insert("prompt_cache_options".into(), json!({"prewarm": true}));
            }
        }
    }

    if let Some(comparison) = &request.cache_comparison {
        let options = map
            .entry("prompt_cache_options")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(options) = options.as_object_mut() {
            options.insert(
                "comparison_response_id".into(),
                comparison
                    .response_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
        }
    }
}

fn encode_logprobs(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mut include = request.include.clone();
    if (request.logprobs == Some(true) || request.top_logprobs.is_some())
        && !include
            .iter()
            .any(|entry| entry == "message.output_text.logprobs")
    {
        include.push("message.output_text.logprobs".into());
    }
    if let Some(top) = request.top_logprobs {
        map.insert("top_logprobs".into(), Value::Number(top.into()));
    }
    if !include.is_empty() {
        map.insert(
            "include".into(),
            Value::Array(include.into_iter().map(Value::String).collect()),
        );
    }
    let _ = ctx;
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
    if message.content.is_empty() {
        ctx.losses.synthesized(
            path,
            "empty assistant message was preserved as an empty text message",
            None,
        );
        input.push(json!({"role": "assistant", "content": ""}));
        return;
    }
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
                report_synthesized_input_item_id(ctx, input.len());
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
                ctx.losses.approximated(
                    path,
                    "Anthropic redacted_thinking was represented as a Responses reasoning item; the block type cannot be distinguished from encrypted reasoning",
                    None,
                );
                report_synthesized_input_item_id(ctx, input.len());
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
                input.push(items::encode_tool_call(tool, None, block_path, ctx));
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
    _message_index: usize,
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
    let output = if let Some(cache) = &result.cache_control {
        let mut parts = encode_content_parts(&result.content, &join_path(path, "content"), ctx);
        let representable = parts
            .last()
            .and_then(Value::as_object)
            .is_some_and(|part| !part.contains_key("prompt_cache_breakpoint"));
        if representable {
            let cache_path = cache
                .source_path
                .clone()
                .unwrap_or_else(|| join_path(path, "cache_control"));
            if let Some(part) = parts.last_mut().and_then(Value::as_object_mut) {
                part.insert(
                    "prompt_cache_breakpoint".into(),
                    crate::convert::cache_control_to_openai(cache, &cache_path, ctx),
                );
            }
            Value::Array(parts)
        } else {
            ctx.losses.dropped(
                join_path(path, "cache_control"),
                "Responses tool outputs cannot carry a cache breakpoint at this content position; it was dropped",
                None,
            );
            encode_tool_output(&result.content, &join_path(path, "content"), ctx)
        }
    } else {
        encode_tool_output(&result.content, &join_path(path, "content"), ctx)
    };
    json!({
        "type": kind,
        "call_id": result.tool_use_id,
        "output": output
    })
}

fn responses_allowed_callers(callers: &[String], path: &str, ctx: &mut Ctx<'_>) -> Vec<String> {
    let mut mapped = Vec::new();
    for (index, caller) in callers.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        match caller.as_str() {
            "direct" | "programmatic" => {
                if !mapped.contains(caller) {
                    mapped.push(caller.clone());
                }
            }
            other if other.starts_with("code_execution") => {
                ctx.losses.approximated(
                    &item_path,
                    "Anthropic `code_execution_*` caller mapped to the Responses `programmatic` caller",
                    Some(&Value::String(other.to_owned())),
                );
                if !mapped.contains(&"programmatic".to_owned()) {
                    mapped.push("programmatic".into());
                }
            }
            other => ctx.losses.dropped(
                &item_path,
                format!("Responses tool `allowed_callers` has no `{other}` value"),
                Some(&Value::String(other.to_owned())),
            ),
        }
    }
    mapped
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
                &crate::util::tool_name_source_path(ctx.from, path, false),
                ctx,
            );
            let parameter_path = crate::util::tool_parameters_source_path(ctx.from, path);
            let parameters = if tool.input_schema.is_object() {
                tool.input_schema.clone()
            } else {
                ctx.losses.invalid(
                    &parameter_path,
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
            let mut strict = tool.strict;
            if strict == Some(true)
                && ctx.from == crate::Format::AnthropicMessages
                && !crate::convert::openai_strict_root_compatible(&parameters)
            {
                ctx.losses.approximated(
                    &parameter_path,
                    "OpenAI strict mode requires an object root without `anyOf`; strict mode was disabled",
                    None,
                );
                strict = Some(false);
            }
            let parameters = if strict == Some(true) && ctx.from == crate::Format::AnthropicMessages
            {
                crate::convert::openai_strict_schema(&parameters, &parameter_path, ctx)
            } else {
                parameters
            };
            if strict == Some(true)
                && ctx.from == crate::Format::AnthropicMessages
                && !crate::convert::openai_strict_root_compatible(&parameters)
            {
                ctx.losses.approximated(
                    &parameter_path,
                    "OpenAI strict mode requires an object root without `anyOf`; strict mode was disabled",
                    None,
                );
                strict = Some(false);
            }
            definition.insert("parameters".into(), parameters);
            // `FunctionTool.strict` is required by the Responses schema. Chat
            // and Anthropic default to non-strict when the field is omitted.
            definition.insert("strict".into(), Value::Bool(strict.unwrap_or(false)));
            if let Some(defer_loading) = tool.defer_loading {
                definition.insert("defer_loading".into(), Value::Bool(defer_loading));
            }
            if let Some(callers) = &tool.allowed_callers {
                let callers =
                    responses_allowed_callers(callers, &join_path(path, "allowed_callers"), ctx);
                if !callers.is_empty() {
                    definition.insert("allowed_callers".into(), json!(callers));
                }
            }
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
            // Responses custom tool names are not constrained by the function
            // name pattern or length limit.
            let name = tool.name.clone();
            definition.insert("name".into(), Value::String(name.clone()));
            if let Some(description) = &tool.description {
                definition.insert("description".into(), Value::String(description.clone()));
            }
            if let Some(format) = &tool.custom_format {
                definition.insert("format".into(), format.clone());
            }
            if let Some(defer_loading) = tool.defer_loading {
                definition.insert("defer_loading".into(), Value::Bool(defer_loading));
            }
            if let Some(callers) = &tool.allowed_callers {
                let callers =
                    responses_allowed_callers(callers, &join_path(path, "allowed_callers"), ctx);
                if !callers.is_empty() {
                    definition.insert("allowed_callers".into(), json!(callers));
                }
            }
            Some((Value::Object(definition), name))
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
    has_web_search: bool,
    choice_path: &str,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    match choice {
        ToolChoice::None => Some(Value::String("none".into())),
        ToolChoice::Auto => (!tool_kinds.is_empty()).then(|| Value::String("auto".into())),
        ToolChoice::Required => {
            if tool_kinds.is_empty() && !has_web_search {
                ctx.losses.dropped(
                    choice_path,
                    "Responses `required` tool_choice is invalid when every tool definition was dropped",
                    None,
                );
                None
            } else {
                Some(Value::String("required".into()))
            }
        }
        ToolChoice::AllowedTools { mode, tools } => {
            let tools: Vec<Value> = tools
                .iter()
                .enumerate()
                .map(|(index, tool)| {
                    let path = format!("/tool_choice/allowed_tools/tools/{index}");
                    let Some(map) = tool.as_object() else {
                        return tool.clone();
                    };
                    let kind = map.get("type").and_then(Value::as_str).unwrap_or_default();
                    let Some(name) = map.get("name").and_then(Value::as_str) else {
                        return tool.clone();
                    };
                    let name_path = if ctx.from == crate::Format::OpenAiResponses {
                        format!("/tool_choice/tools/{index}/name")
                    } else {
                        format!(
                            "{path}/{}/name",
                            if kind == "custom" {
                                "custom"
                            } else {
                                "function"
                            }
                        )
                    };
                    let name = if kind == "custom" {
                        name.to_owned()
                    } else {
                        crate::util::sanitize_openai_responses_function_name(name, &name_path, ctx)
                    };
                    json!({"type": kind, "name": name})
                })
                .collect();
            Some(json!({
                "type": "allowed_tools",
                "mode": mode.as_str(),
                "tools": tools
            }))
        }
        ToolChoice::Hosted { name } => {
            if name == "web_search" && has_web_search {
                Some(json!({
                    "type": "allowed_tools",
                    "mode": "required",
                    "tools": [{"type": "web_search"}]
                }))
            } else {
                ctx.losses.dropped(
                    choice_path,
                    "the referenced hosted tool definition was dropped, so the hosted tool_choice was removed",
                    Some(&Value::String(name.clone())),
                );
                None
            }
        }
        ToolChoice::Specific { name } => {
            // Custom tool names are passed through unchanged; function names
            // are sanitized to the Responses 128-character limit.
            let candidate = if tool_kinds.contains_key(name) {
                name.clone()
            } else {
                crate::util::sanitized_openai_responses_function_name(name)
                    .unwrap_or_else(|| name.clone())
            };
            let Some(kind) = tool_kinds.get(&candidate).cloned() else {
                if has_web_search && name == "web_search" {
                    // Responses can force a hosted tool through `allowed_tools`
                    // with a single entry.
                    return Some(json!({
                        "type": "allowed_tools",
                        "mode": "required",
                        "tools": [{"type": "web_search"}]
                    }));
                }
                ctx.losses.dropped(
                    choice_path,
                    "the referenced tool definition was dropped, so the named tool_choice was removed",
                    Some(&Value::String(name.clone())),
                );
                return None;
            };
            let output_name = if kind == ToolKind::Custom {
                name.clone()
            } else {
                crate::util::sanitize_openai_responses_function_name(
                    name,
                    &crate::util::tool_name_source_path(ctx.from, choice_path, false),
                    ctx,
                )
            };
            if kind == ToolKind::Custom {
                return Some(json!({"type": "custom", "name": output_name}));
            }
            Some(json!({"type": "function", "name": output_name}))
        }
    }
}

fn encode_reasoning(request: &Request, map: &mut Map<String, Value>, ctx: &mut Ctx<'_>) {
    let mut reasoning = Map::new();
    let disabled = matches!(request.reasoning.mode, Some(ReasoningMode::Disabled));
    if disabled {
        // An explicit disabled mode wins over a contradictory effort value.
        reasoning.insert("effort".into(), Value::String("none".into()));
        if request.reasoning.effort.is_some() {
            ctx.losses.dropped(
                crate::util::source_path(
                    ctx.from,
                    "output_config/effort",
                    "reasoning_effort",
                    "reasoning/effort",
                ),
                "Anthropic disabled thinking overrides the effort value; the target disables reasoning",
                None,
            );
        }
    } else if let Some(effort) = request.reasoning.effort {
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
            // Chat Completions nests the schema definition under `json_schema`;
            // Responses and Anthropic keep the fields directly on the format.
            let format_path = if ctx.from == crate::Format::OpenAiChatCompletions {
                join_path(path, "json_schema")
            } else {
                path.to_owned()
            };
            let name = match name {
                Some(name) => match crate::util::sanitized_openai_function_name(name) {
                    Some(sanitized) => {
                        ctx.losses.approximated(
                            join_path(&format_path, "name"),
                            "JSON schema name is not valid for Responses; a deterministic sanitized name was synthesized",
                            Some(&Value::String(name.clone())),
                        );
                        sanitized
                    }
                    None => name.clone(),
                },
                None => {
                    ctx.losses.synthesized(
                        join_path(&format_path, "name"),
                        "Responses JSON-schema output formats require a name; `structured_output` was synthesized",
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
            let mut strict = match strict {
                Some(strict) => *strict,
                // Chat Completions defaults to non-strict; Anthropic
                // structured outputs always enforce the schema.
                None => ctx.from == crate::Format::AnthropicMessages,
            };
            if strict
                && ctx.from == crate::Format::AnthropicMessages
                && !crate::convert::openai_strict_root_compatible(schema)
            {
                ctx.losses.approximated(
                    join_path(&format_path, "schema"),
                    "OpenAI strict mode requires an object root without `anyOf`; strict mode was disabled",
                    None,
                );
                strict = false;
            }
            let mut schema = schema.clone();
            if strict && ctx.from == crate::Format::AnthropicMessages {
                schema = crate::convert::openai_strict_schema(
                    &schema,
                    &join_path(&format_path, "schema"),
                    ctx,
                );
                if !crate::convert::openai_strict_root_compatible(&schema) {
                    ctx.losses.approximated(
                        join_path(&format_path, "schema"),
                        "OpenAI strict mode requires an object root without `anyOf`; strict mode was disabled",
                        None,
                    );
                    strict = false;
                }
            }
            definition.insert("schema".into(), schema);
            definition.insert("strict".into(), Value::Bool(strict));
            Value::Object(definition)
        }
    }
}

fn synthesized_item_id(kind: &str, message_index: usize, item_index: usize) -> String {
    format!("{kind}_{message_index}_{item_index}")
}

fn report_synthesized_input_item_id(ctx: &mut Ctx<'_>, item_index: usize) {
    ctx.losses.synthesized(
        format!("/input/{item_index}/id"),
        "Responses input item id was synthesized",
        None,
    );
}
