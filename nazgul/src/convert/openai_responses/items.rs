use serde_json::{Map, Value, json};

use crate::{
    ir::{ThinkingBlock, ToolUseBlock},
    util::{Ctx, join_path},
};

/// Render a Responses `reasoning` item.
pub(crate) fn reasoning(id: &str, text: &str, encrypted: Option<&str>, status: &str) -> Value {
    let mut item = Map::new();
    item.insert("type".into(), Value::String("reasoning".into()));
    item.insert("id".into(), Value::String(id.to_owned()));
    item.insert("summary".into(), Value::Array(Vec::new()));
    item.insert("status".into(), Value::String(status.to_owned()));
    if !text.is_empty() {
        item.insert(
            "content".into(),
            json!([{"type": "reasoning_text", "text": text}]),
        );
    }
    if let Some(encrypted) = encrypted {
        item.insert(
            "encrypted_content".into(),
            Value::String(encrypted.to_owned()),
        );
    }
    Value::Object(item)
}

/// Render a redacted-thinking block as a Responses `reasoning` item carrying
/// only `encrypted_content`.
pub(crate) fn redacted_reasoning(id: &str, data: &str, status: &str) -> Value {
    reasoning(id, "", Some(data), status)
}

/// Render a Responses `function_call` item.
pub(crate) fn function_call(
    id: &str,
    call_id: &str,
    name: &str,
    arguments: &str,
    status: &str,
) -> Value {
    json!({
        "type": "function_call",
        "id": id,
        "call_id": call_id,
        "name": name,
        "arguments": arguments,
        "status": status
    })
}

/// Render a Responses `custom_tool_call` item.
pub(crate) fn custom_tool_call(
    id: &str,
    call_id: &str,
    name: &str,
    input: &str,
    status: &str,
) -> Value {
    json!({
        "type": "custom_tool_call",
        "id": id,
        "call_id": call_id,
        "name": name,
        "input": input,
        "status": status
    })
}

/// Encode an IR thinking block as a Responses reasoning item. The item ids of
/// replayed input items and output items use different prefixes, so the caller
/// supplies the finished id.
pub(crate) fn encode_reasoning(
    thinking: &ThinkingBlock,
    id: String,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    if thinking.text.is_empty() {
        ctx.losses.synthesized(
            path,
            "empty Anthropic thinking block kept as an empty reasoning item",
            None,
        );
    }
    reasoning(
        &id,
        &thinking.text,
        thinking.signature.as_deref(),
        "completed",
    )
}

/// Encode an IR tool-use block as a Responses call item, reporting fields the
/// target cannot represent.
pub(crate) fn encode_tool_call(
    tool: &ToolUseBlock,
    id: String,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    if tool.cache_control.is_some() {
        ctx.losses.dropped(
            join_path(path, "cache_control"),
            "Responses tool calls cannot carry a cache breakpoint",
            None,
        );
    }
    if tool.caller.is_some() {
        ctx.losses.dropped(
            join_path(path, "caller"),
            "tool call `caller` has no Responses representation",
            tool.caller.as_ref(),
        );
    }
    if tool.toolset_name.is_some() {
        ctx.losses.dropped(
            join_path(path, "toolset_name"),
            "tool call `toolset_name` has no Responses representation",
            None,
        );
    }
    if let Some(raw_input) = &tool.custom_input {
        return custom_tool_call(&id, &tool.id, &tool.name, raw_input, "completed");
    }
    let arguments = serde_json::to_string(&tool.input).unwrap_or_else(|_| "{}".into());
    let name = crate::util::sanitize_openai_responses_function_name(
        &tool.name,
        &join_path(path, "name"),
        ctx,
    );
    function_call(&id, &tool.id, &name, &arguments, "completed")
}
