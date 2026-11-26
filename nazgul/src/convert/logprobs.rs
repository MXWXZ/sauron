//! OpenAI token-logprob schema normalization.
//!
//! Chat Completions and Responses use different required members for token
//! logprobs. Chat requires `bytes` (nullable) and `top_logprobs`; Responses
//! requires `bytes` to be a non-null array. Conversions must not pass entries
//! through verbatim across that schema boundary.

use serde_json::{Map, Value, json};

use crate::util::{Ctx, join_path};

/// Reconstruct the bytes a token logprob describes. Providers may split a
/// multi-byte UTF-8 character across several tokens; the escaped `token`
/// strings of those fragments never concatenate to the decoded content, but the
/// documented `bytes` arrays do.
fn entry_bytes(entry: &Value) -> Option<Vec<u8>> {
    if let Some(bytes) = entry.get("bytes").and_then(Value::as_array) {
        let mut output = Vec::with_capacity(bytes.len());
        let mut valid = true;
        for byte in bytes {
            match byte.as_u64().and_then(|value| u8::try_from(value).ok()) {
                Some(byte) => output.push(byte),
                None => {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            return Some(output);
        }
    }
    entry
        .get("token")
        .and_then(Value::as_str)
        .map(|token| token.as_bytes().to_vec())
}

/// Align Chat token logprobs with the text they are supposed to describe.
///
/// Some providers include hidden reasoning or end-of-sequence tokens in the
/// `logprobs.content` list. Keep only a suffix whose concatenated tokens equal
/// `text`; report anything dropped.
pub(crate) fn align_to_text(
    text: &str,
    entries: &[Value],
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Vec<Value> {
    if entries.is_empty() {
        return Vec::new();
    }
    let text_bytes = text.as_bytes();
    let concatenated = |items: &[Value]| -> Vec<u8> {
        items
            .iter()
            .flat_map(|entry| entry_bytes(entry).unwrap_or_default())
            .collect()
    };
    if concatenated(entries) == text_bytes {
        return entries.to_vec();
    }
    // Find a contiguous token window that exactly spans the text; providers may
    // add hidden reasoning tokens before and end-of-sequence tokens after it.
    for start in 0..entries.len() {
        let mut accumulated = Vec::new();
        for end in start..entries.len() {
            accumulated.extend(entry_bytes(&entries[end]).unwrap_or_default());
            if accumulated == text_bytes {
                let mut dropped = entries[..start].to_vec();
                dropped.extend_from_slice(&entries[end + 1..]);
                if !dropped.is_empty() {
                    ctx.losses.dropped(
                        path,
                        "logprobs included tokens that are not part of the message content; they were dropped",
                        Some(&Value::Array(dropped)),
                    );
                }
                return entries[start..=end].to_vec();
            }
            if !text_bytes.starts_with(&accumulated) {
                break;
            }
        }
    }
    if text.is_empty() {
        return Vec::new();
    }
    ctx.losses.dropped(
        path,
        "logprobs do not align with the message content; they were dropped",
        Some(&Value::Array(entries.to_vec())),
    );
    Vec::new()
}

/// Normalize entries into the Chat Completions `ChatCompletionTokenLogprob`
/// shape. Missing `bytes`/`top_logprobs` are synthesized as `null`/`[]`
/// because the source schema does not carry them.
pub(crate) fn to_chat(entries: &[Value], path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let mut output = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let entry_path = join_path(path, &index.to_string());
        let Some(map) = entry.as_object() else {
            ctx.losses
                .invalid(&entry_path, "logprob entry must be an object", Some(entry));
            continue;
        };
        let mut map = map.clone();
        map.entry("bytes").or_insert(Value::Null);
        let mut top_logprobs = map
            .get("top_logprobs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for top in &mut top_logprobs {
            if let Some(top) = top.as_object_mut() {
                top.entry("bytes").or_insert(Value::Null);
            }
        }
        map.insert("top_logprobs".into(), Value::Array(top_logprobs));
        output.push(Value::Object(map));
    }
    output
}

/// Normalize entries into the Responses `LogProb` shape. Chat permits
/// `bytes: null`; Responses requires an array, so null/missing bytes become an
/// empty array with an approximation loss.
pub(crate) fn to_responses(entries: &[Value], path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let mut output = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let entry_path = join_path(path, &index.to_string());
        let Some(map) = entry.as_object() else {
            ctx.losses
                .invalid(&entry_path, "logprob entry must be an object", Some(entry));
            continue;
        };
        let mut map = map.clone();
        normalize_bytes(&mut map, &join_path(&entry_path, "bytes"), ctx);
        let mut top_logprobs = map
            .get("top_logprobs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (top_index, top) in top_logprobs.iter_mut().enumerate() {
            if let Some(top_map) = top.as_object_mut() {
                normalize_bytes(
                    top_map,
                    &join_path(
                        &join_path(
                            &join_path(&entry_path, "top_logprobs"),
                            &top_index.to_string(),
                        ),
                        "bytes",
                    ),
                    ctx,
                );
            }
        }
        map.insert("top_logprobs".into(), Value::Array(top_logprobs));
        output.push(Value::Object(map));
    }
    output
}

fn normalize_bytes(map: &mut Map<String, Value>, path: &str, ctx: &mut Ctx<'_>) {
    if map.get("bytes").is_some_and(Value::is_array) {
        return;
    }
    let missing = map.get("bytes").is_none();
    let value = map.remove("bytes");
    let loss_path = if missing {
        // A missing field is outside the documented schema; point the loss at
        // the logprob entry, which does resolve in the source.
        path.strip_suffix("/bytes").unwrap_or(path).to_owned()
    } else {
        path.to_owned()
    };
    ctx.losses.approximated(
        loss_path,
        if missing {
            "Chat logprob entry has no `bytes`; an empty array was synthesized for Responses"
        } else {
            "Chat logprob `bytes` was null; an empty array was synthesized for Responses"
        },
        value.as_ref(),
    );
    map.insert("bytes".into(), json!([]));
}
