//! Conversion of OpenAI URL citation annotations.
//!
//! Chat Completions stores annotations as message-level
//! `{type: "url_citation", url_citation: {url, title, start_index, end_index}}`
//! objects, while Responses stores them inline on `output_text` parts as
//! `{type: "url_citation", url, title, start_index, end_index}`. The IR keeps a
//! single canonical flat shape so each codec only converts its own nesting.

use serde_json::{Map, Value, json};

use crate::util::{Ctx, as_array, as_object, get_string, get_u64, join_path};

/// Decode Chat Completions message-level annotations into canonical form.
pub(crate) fn decode_chat(value: Option<&Value>, path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Vec::new();
    };
    let Ok(items) = as_array(value, path, ctx) else {
        return Vec::new();
    };
    let mut annotations = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        let Ok(map) = as_object(item, &item_path, ctx) else {
            continue;
        };
        let Some(kind) = get_string(map, "type", &item_path, ctx).ok().flatten() else {
            continue;
        };
        if kind != "url_citation" {
            ctx.losses.dropped(
                &item_path,
                format!("unknown Chat annotation type `{kind}` has no representation"),
                Some(item),
            );
            continue;
        }
        let Some(nested) = map.get("url_citation") else {
            ctx.losses.invalid(
                &item_path,
                "url_citation annotation is missing `url_citation`",
                Some(item),
            );
            continue;
        };
        let nested_path = join_path(&item_path, "url_citation");
        let Ok(nested) = as_object(nested, &nested_path, ctx) else {
            continue;
        };
        if let Some(annotation) = canonical(nested, &nested_path, ctx) {
            annotations.push(annotation);
        }
    }
    annotations
}

/// Decode Responses `output_text.annotations` into canonical form.
pub(crate) fn decode_responses(value: Option<&Value>, path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Vec::new();
    };
    let Ok(items) = as_array(value, path, ctx) else {
        return Vec::new();
    };
    let mut annotations = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        let Ok(map) = as_object(item, &item_path, ctx) else {
            continue;
        };
        let Some(kind) = get_string(map, "type", &item_path, ctx).ok().flatten() else {
            continue;
        };
        if kind != "url_citation" {
            ctx.losses.dropped(
                &item_path,
                format!("unknown Responses annotation type `{kind}` has no representation"),
                Some(item),
            );
            continue;
        }
        if let Some(annotation) = canonical(map, &item_path, ctx) {
            annotations.push(annotation);
        }
    }
    annotations
}

fn canonical(map: &Map<String, Value>, path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    let Some(url) = get_string(map, "url", path, ctx).ok().flatten() else {
        ctx.losses
            .invalid(path, "url_citation annotation is missing `url`", None);
        return None;
    };
    let title = get_string(map, "title", path, ctx).ok().flatten();
    let start_index = get_u64(map, "start_index", path, ctx).ok().flatten();
    let end_index = get_u64(map, "end_index", path, ctx).ok().flatten();
    ctx.unknown_fields(
        map,
        &["type", "url", "title", "start_index", "end_index"],
        path,
    );
    Some(json!({
        "type": "url_citation",
        "url": url,
        "title": title,
        "start_index": start_index,
        "end_index": end_index,
    }))
}

/// Render canonical annotations as a Chat Completions message-level array.
pub(crate) fn encode_chat(annotations: &[Value], path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    if annotations.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    for (index, annotation) in annotations.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        let Some(map) = annotation.as_object() else {
            continue;
        };
        if map.get("type").and_then(Value::as_str) != Some("url_citation") {
            ctx.losses.dropped(
                &item_path,
                "annotation type has no Chat Completions representation",
                Some(annotation),
            );
            continue;
        }
        let mut nested = Map::new();
        for field in ["url", "title", "start_index", "end_index"] {
            if let Some(value) = map.get(field).filter(|value| !value.is_null()) {
                nested.insert(field.into(), value.clone());
            }
        }
        items.push(json!({"type": "url_citation", "url_citation": nested}));
    }
    (!items.is_empty()).then_some(Value::Array(items))
}

/// Render canonical annotations as Responses `output_text.annotations`.
pub(crate) fn encode_responses(annotations: &[Value], path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let mut items = Vec::new();
    for (index, annotation) in annotations.iter().enumerate() {
        let item_path = join_path(path, &index.to_string());
        let Some(map) = annotation.as_object() else {
            continue;
        };
        if map.get("type").and_then(Value::as_str) != Some("url_citation") {
            ctx.losses.dropped(
                &item_path,
                "annotation type has no Responses representation",
                Some(annotation),
            );
            continue;
        }
        items.push(annotation.clone());
    }
    items
}
