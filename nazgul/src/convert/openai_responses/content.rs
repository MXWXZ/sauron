use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{infer_media_type_hint, is_image_media_type},
    ir::{
        AudioBlock, Block, DocumentBlock, DocumentSource, ImageBlock, ImageSource, RefusalBlock,
        TextBlock,
    },
    util::{Ctx, as_object, as_str, get_string, join_path, required_string, type_name},
};

use super::super::openai_chat::content::parse_data_url;
use super::super::openai_chat::content::{decode_cache_breakpoint, encode_cache_breakpoint};

const IMAGE_PART_KEYS: &[&str] = &[
    "type",
    "image_url",
    "file_id",
    "detail",
    "prompt_cache_breakpoint",
];
const FILE_PART_KEYS: &[&str] = &[
    "type",
    "file_id",
    "filename",
    "file_data",
    "file_url",
    "detail",
    "prompt_cache_breakpoint",
];
const TEXT_PART_KEYS: &[&str] = &["type", "text", "prompt_cache_breakpoint"];
const OUTPUT_TEXT_PART_KEYS: &[&str] = &["type", "text", "annotations", "logprobs"];

/// Decode `EasyInputMessage.content` (a string or an array of input content
/// parts).
pub(crate) fn decode_message_content(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    match value {
        Value::String(text) => Ok(vec![Block::Text(TextBlock {
            text: text.clone(),
            source_path: path.to_owned(),
            ..Default::default()
        })]),
        Value::Array(parts) => {
            let mut blocks = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                if let Some(block) = decode_part(part, &join_path(path, &index.to_string()), ctx)? {
                    blocks.push(block);
                }
            }
            Ok(blocks)
        }
        other => Err(ctx.invalid(
            path,
            format!("expected string or array, found {}", type_name(other)),
        )),
    }
}

/// Decode the `output` field of a `function_call_output` /
/// `custom_tool_call_output` item (a string or an array of input content
/// parts).
pub(crate) fn decode_tool_output(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    decode_message_content(value, path, ctx)
}

fn decode_part(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Option<Block>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = as_str(
        map.get("type")
            .ok_or_else(|| ctx.invalid(path, "missing content part type"))?,
        &join_path(path, "type"),
        ctx,
    )?;
    let block = match kind {
        "input_text" | "output_text" => decode_text_part(map, kind, path, ctx)?,
        // Not part of the Responses schema, but emitted by some compatible
        // providers. `input_text` is the correct type.
        "text" => {
            ctx.losses.approximated(
                path,
                "non-standard `text` content part mapped to `input_text`",
                Some(value),
            );
            decode_text_part(map, kind, path, ctx)?
        }
        "refusal" => {
            let text = required_string(map, "refusal", path, ctx)?;
            ctx.unknown_fields(map, &["type", "refusal"], path);
            Some(Block::Refusal(RefusalBlock {
                text,
                source_path: path.to_owned(),
            }))
        }
        "input_image" => decode_image_part(map, path, ctx)?,
        "input_file" => decode_file_part(map, path, ctx)?,
        "input_audio" => decode_audio_part(map, path, ctx)?,
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown Responses content part type `{other}`"),
                Some(value),
            );
            None
        }
    };
    Ok(block)
}

fn decode_text_part(
    map: &Map<String, Value>,
    kind: &str,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let text = required_string(map, "text", path, ctx)?;
    if kind == "output_text" {
        for field in ["annotations", "logprobs"] {
            if let Some(value) = map
                .get(field)
                .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
            {
                ctx.losses.dropped(
                    join_path(path, field),
                    format!("{} has no `{field}` on text content", ctx.to),
                    Some(value),
                );
            }
        }
        ctx.unknown_fields(map, OUTPUT_TEXT_PART_KEYS, path);
    } else {
        ctx.unknown_fields(map, TEXT_PART_KEYS, path);
    }
    Ok(Some(Block::Text(TextBlock {
        text,
        cache_control: decode_cache_breakpoint(map, path, ctx)?,
        citations: Vec::new(),
        annotations: Vec::new(),
        annotations_path: String::new(),
        logprobs: Vec::new(),
        logprobs_path: String::new(),
        source_path: path.to_owned(),
    })))
}

fn decode_image_part(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let image_url = get_string(map, "image_url", path, ctx)?;
    let file_id = get_string(map, "file_id", path, ctx)?;
    let detail = get_string(map, "detail", path, ctx)?;
    let detail = match detail {
        Some(detail) if matches!(detail.as_str(), "auto" | "low" | "high" | "original") => {
            Some(detail)
        }
        Some(other) => {
            ctx.losses.dropped(
                join_path(path, "detail"),
                format!("unknown image detail level `{other}`"),
                map.get("detail"),
            );
            None
        }
        None => None,
    };
    let source = if let Some(url) = image_url {
        if file_id.is_some() {
            ctx.losses.dropped(
                join_path(path, "file_id"),
                "both `image_url` and `file_id` were supplied; `file_id` was ignored",
                map.get("file_id"),
            );
        }
        match parse_data_url(&url) {
            Some((media_type, data)) => {
                if !is_image_media_type(media_type) {
                    ctx.losses.invalid(
                        join_path(path, "image_url"),
                        format!("image data URL has the non-image media type `{media_type}`"),
                        Some(&Value::String(url)),
                    );
                    return Ok(None);
                }
                ImageSource::Base64 {
                    media_type: media_type.to_owned(),
                    data: data.to_owned(),
                }
            }
            None => ImageSource::Url(url),
        }
    } else if let Some(file_id) = file_id {
        ImageSource::FileId(file_id)
    } else {
        ctx.losses.invalid(
            path,
            "input_image part has neither `image_url` nor `file_id`",
            None,
        );
        return Ok(None);
    };
    ctx.unknown_fields(map, IMAGE_PART_KEYS, path);
    Ok(Some(Block::Image(ImageBlock {
        source,
        detail,
        cache_control: decode_cache_breakpoint(map, path, ctx)?,
        transformations: None,
        source_path: path.to_owned(),
    })))
}

fn decode_file_part(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let file_id = get_string(map, "file_id", path, ctx)?;
    let filename = get_string(map, "filename", path, ctx)?;
    let file_data = get_string(map, "file_data", path, ctx)?;
    let file_url = get_string(map, "file_url", path, ctx)?;
    let detail = get_string(map, "detail", path, ctx)?;
    let cache_control = decode_cache_breakpoint(map, path, ctx)?;

    let supplied = [file_id.is_some(), file_data.is_some(), file_url.is_some()]
        .into_iter()
        .filter(|supplied| *supplied)
        .count();
    if supplied == 0 {
        ctx.losses.invalid(
            path,
            "input_file part has none of `file_id`, `file_data` or `file_url`",
            None,
        );
        return Ok(None);
    }
    if supplied > 1 {
        let selected = if file_id.is_some() {
            "file_id"
        } else if file_url.is_some() {
            "file_url"
        } else {
            "file_data"
        };
        for field in ["file_data", "file_url", "file_id"] {
            if field == selected {
                continue;
            }
            if map.get(field).is_some_and(|value| !value.is_null()) {
                ctx.losses.dropped(
                    join_path(path, field),
                    "only one of `file_id`, `file_data` and `file_url` is used; the others were ignored",
                    map.get(field),
                );
            }
        }
    }

    let image_hint = filename
        .as_deref()
        .and_then(|name| infer_media_type_hint(Some(name), false))
        .as_deref()
        .is_some_and(is_image_media_type);

    if let Some(file_id) = file_id {
        ctx.unknown_fields(map, FILE_PART_KEYS, path);
        if image_hint {
            return Ok(Some(image_block(
                ImageSource::FileId(file_id),
                detail,
                cache_control,
                path,
            )));
        }
        return Ok(Some(document_block(
            DocumentSource::FileId(file_id),
            filename,
            cache_control,
            path,
            detail,
            map,
            ctx,
        )));
    }

    if let Some(url) = file_url {
        ctx.unknown_fields(map, FILE_PART_KEYS, path);
        if image_hint {
            return Ok(Some(image_block(
                ImageSource::Url(url),
                detail,
                cache_control,
                path,
            )));
        }
        return Ok(Some(document_block(
            DocumentSource::Url(url),
            filename,
            cache_control,
            path,
            detail,
            map,
            ctx,
        )));
    }

    let Some(encoded) = file_data else {
        ctx.unknown_fields(map, FILE_PART_KEYS, path);
        return Ok(None);
    };
    let (media_type, data) = match parse_data_url(&encoded) {
        Some((media_type, data)) => (media_type.to_owned(), data.to_owned()),
        None => {
            let media_type = infer_media_type_hint(filename.as_deref(), true)
                .unwrap_or_else(|| "application/octet-stream".into());
            (media_type, encoded)
        }
    };
    ctx.unknown_fields(map, FILE_PART_KEYS, path);
    if is_image_media_type(&media_type) {
        return Ok(Some(image_block(
            ImageSource::Base64 { media_type, data },
            detail,
            cache_control,
            path,
        )));
    }
    if media_type == "application/pdf" {
        return Ok(Some(document_block(
            DocumentSource::Base64 { media_type, data },
            filename,
            cache_control,
            path,
            detail,
            map,
            ctx,
        )));
    }
    if crate::convert::capabilities::is_text_media_type(&media_type) {
        if media_type != "text/plain" {
            ctx.losses.approximated(
                join_path(path, "file_data"),
                format!("text document media type `{media_type}` mapped to `text/plain`"),
                None,
            );
        }
        match STANDARD.decode(data.as_bytes()) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    return Ok(Some(document_block(
                        DocumentSource::PlainText { data: text },
                        filename,
                        cache_control,
                        path,
                        detail,
                        map,
                        ctx,
                    )));
                }
                Err(error) => {
                    ctx.losses.invalid(
                        join_path(path, "file_data"),
                        format!("text file is not valid UTF-8: {error}"),
                        None,
                    );
                }
            },
            Err(error) => {
                ctx.losses.invalid(
                    join_path(path, "file_data"),
                    format!("file_data is not valid base64: {error}"),
                    None,
                );
            }
        }
        return Ok(None);
    }
    // Preserve non-PDF binary documents; a Responses target can represent
    // them as `input_file`, while Chat/Anthropic encoders report the loss.
    Ok(Some(document_block(
        DocumentSource::Base64 { media_type, data },
        filename,
        cache_control,
        path,
        detail,
        map,
        ctx,
    )))
}

fn image_block(
    source: ImageSource,
    detail: Option<String>,
    cache_control: Option<crate::ir::CacheControl>,
    path: &str,
) -> Block {
    Block::Image(ImageBlock {
        source,
        detail,
        cache_control,
        transformations: None,
        source_path: path.to_owned(),
    })
}

fn document_block(
    source: DocumentSource,
    title: Option<String>,
    cache_control: Option<crate::ir::CacheControl>,
    path: &str,
    detail: Option<String>,
    map: &Map<String, Value>,
    ctx: &mut Ctx<'_>,
) -> Block {
    if detail.is_some() {
        ctx.losses.dropped(
            join_path(path, "detail"),
            format!(
                "the document detail level has no representation in {}",
                ctx.to
            ),
            map.get("detail"),
        );
    }
    Block::Document(DocumentBlock {
        source,
        title,
        context: None,
        citations_enabled: None,
        cache_control,
        source_path: path.to_owned(),
    })
}

fn decode_audio_part(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let audio = as_object(
        map.get("input_audio")
            .ok_or_else(|| ctx.invalid(path, "input_audio part is missing `input_audio`"))?,
        &join_path(path, "input_audio"),
        ctx,
    )?;
    let data = required_string(audio, "data", &join_path(path, "input_audio"), ctx)?;
    let format = required_string(audio, "format", &join_path(path, "input_audio"), ctx)?;
    ctx.unknown_fields(audio, &["data", "format"], &join_path(path, "input_audio"));
    if map
        .get("prompt_cache_breakpoint")
        .is_some_and(|value| !value.is_null())
    {
        ctx.losses.dropped(
            join_path(path, "prompt_cache_breakpoint"),
            "audio content cannot carry an Anthropic cache breakpoint",
            map.get("prompt_cache_breakpoint"),
        );
    }
    ctx.unknown_fields(
        map,
        &["type", "input_audio", "prompt_cache_breakpoint"],
        path,
    );
    Ok(Some(Block::Audio(AudioBlock {
        data,
        format,
        source_path: path.to_owned(),
    })))
}

/// Encode blocks as Responses input content parts (`input_text`,
/// `input_image`, `input_file`). The official Responses input content union
/// does not include audio.
pub(crate) fn encode_content_parts(blocks: &[Block], path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let mut parts = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let fallback = join_path(path, &index.to_string());
        let block_path = block.source_path_or(&fallback);
        match block {
            Block::Text(text) => {
                if !text.citations.is_empty() {
                    ctx.losses.dropped(
                        join_path(block_path, "citations"),
                        "Responses input content has no citation field",
                        None,
                    );
                }
                if !text.annotations.is_empty() {
                    let annotations_path = if text.annotations_path.is_empty() {
                        join_path(block_path, "annotations")
                    } else {
                        text.annotations_path.clone()
                    };
                    ctx.losses.dropped(
                        annotations_path,
                        "Responses input content has no annotation field",
                        Some(&Value::Array(text.annotations.clone())),
                    );
                }
                parts.push(encode_text_part(text, block_path, ctx));
            }
            Block::Image(image) => parts.push(encode_image_part(image, block_path, ctx)),
            Block::Document(document) => {
                parts.extend(encode_document_parts(document, block_path, ctx))
            }
            Block::Audio(audio) => {
                ctx.losses.dropped(
                    block_path,
                    "Responses message content does not support audio input",
                    Some(&Value::String(audio.format.clone())),
                );
            }
            Block::Refusal(refusal) => {
                ctx.losses.dropped(
                    block_path,
                    "refusal content is only valid in an assistant message item",
                    Some(&Value::String(refusal.text.clone())),
                );
            }
            Block::ToolUse(_)
            | Block::ToolResult(_)
            | Block::Thinking(_)
            | Block::RedactedThinking(_)
            | Block::Opaque(_) => {
                ctx.losses.dropped(
                    block_path,
                    "this block type cannot appear in Responses input message content",
                    None,
                );
            }
        }
    }
    parts
}

/// Likely a single plain text block, which `EasyInputMessage.content` can
/// carry as a bare string.
pub(crate) fn plain_text_content(blocks: &[Block]) -> Option<&str> {
    match blocks {
        [Block::Text(text)]
            if text.cache_control.is_none()
                && text.citations.is_empty()
                && text.annotations.is_empty() =>
        {
            Some(&text.text)
        }
        _ => None,
    }
}

/// Encode assistant message content as Responses output content parts
/// (`output_text` and `refusal`), used when replaying assistant messages.
pub(crate) fn encode_output_content_parts(
    blocks: &[Block],
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Vec<Value> {
    let mut parts = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let fallback = join_path(path, &index.to_string());
        let block_path = block.source_path_or(&fallback);
        match block {
            Block::Text(text) => {
                if text.cache_control.is_some() {
                    ctx.losses.dropped(
                        join_path(block_path, "cache_control"),
                        "Responses `output_text` parts cannot carry a cache breakpoint",
                        None,
                    );
                }
                if !text.citations.is_empty() {
                    ctx.losses.dropped(
                        join_path(block_path, "citations"),
                        "Responses `output_text` parts have no citation field",
                        None,
                    );
                }
                let annotations = crate::convert::annotations::encode_responses(
                    &text.annotations,
                    &join_path(block_path, "annotations"),
                    ctx,
                );
                let logprobs_path = if text.logprobs_path.is_empty() {
                    join_path(block_path, "logprobs")
                } else {
                    text.logprobs_path.clone()
                };
                let logprobs =
                    crate::convert::logprobs::to_responses(&text.logprobs, &logprobs_path, ctx);
                parts.push(json!({
                    "type": "output_text",
                    "text": text.text.clone(),
                    "annotations": annotations,
                    "logprobs": logprobs
                }));
            }
            Block::Refusal(refusal) => {
                parts.push(json!({"type": "refusal", "refusal": refusal.text.clone()}));
            }
            other => {
                ctx.losses.dropped(
                    block_path,
                    format!(
                        "{} cannot appear in a Responses message content part",
                        other.kind_name()
                    ),
                    None,
                );
            }
        }
    }
    parts
}

fn encode_text_part(text: &TextBlock, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let mut part = Map::new();
    part.insert("type".into(), Value::String("input_text".into()));
    part.insert("text".into(), Value::String(text.text.clone()));
    if !text.logprobs.is_empty() {
        ctx.losses.dropped(
            join_path(path, "logprobs"),
            "Responses input_text parts have no logprobs field",
            Some(&Value::Array(text.logprobs.clone())),
        );
    }
    if let Some(cache) = &text.cache_control {
        part.insert(
            "prompt_cache_breakpoint".into(),
            encode_cache_breakpoint(cache, &join_path(path, "cache_control"), ctx),
        );
    }
    Value::Object(part)
}

fn encode_image_part(image: &ImageBlock, path: &str, ctx: &mut Ctx<'_>) -> Value {
    if let Some(transformations) = &image.transformations {
        ctx.losses.dropped(
            join_path(path, "transformations"),
            "Responses images have no transformations field",
            Some(transformations),
        );
    }
    let mut part = Map::new();
    part.insert("type".into(), Value::String("input_image".into()));
    match &image.source {
        ImageSource::Base64 { media_type, data } => {
            if !is_image_media_type(media_type) {
                ctx.losses.invalid(
                    join_path(path, "source/media_type"),
                    format!("unsupported image media type `{media_type}`"),
                    None,
                );
                // Keep the response structurally valid.
                part.insert("image_url".into(), Value::Null);
            } else {
                part.insert(
                    "image_url".into(),
                    Value::String(format!("data:{media_type};base64,{data}")),
                );
            }
        }
        ImageSource::Url(url) => {
            part.insert("image_url".into(), Value::String(url.clone()));
        }
        ImageSource::FileId(file_id) => {
            if crate::convert::capabilities::file_id_namespace_changes(ctx.from, ctx.to) {
                ctx.losses.approximated(
                    path,
                    "file_id is provider-scoped; the reference may not resolve on the target provider",
                    Some(&Value::String(file_id.clone())),
                );
            }
            part.insert("file_id".into(), Value::String(file_id.clone()));
        }
    }
    // The Responses input_image schema requires `detail`; both Chat and
    // Anthropic default to automatic detail selection when none is supplied.
    part.insert(
        "detail".into(),
        Value::String(image.detail.clone().unwrap_or_else(|| "auto".to_owned())),
    );
    if let Some(cache) = &image.cache_control {
        part.insert(
            "prompt_cache_breakpoint".into(),
            encode_cache_breakpoint(cache, &join_path(path, "cache_control"), ctx),
        );
    }
    Value::Object(part)
}

fn encode_document_parts(document: &DocumentBlock, path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    if document.context.is_some() {
        ctx.losses.dropped(
            join_path(path, "context"),
            "Responses file inputs have no document context field",
            document
                .context
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .as_ref(),
        );
    }
    if document.citations_enabled == Some(true) {
        ctx.losses.dropped(
            join_path(path, "citations"),
            "Responses file inputs have no citation configuration",
            None,
        );
    }
    let mut file = Map::new();
    if let Some(title) = &document.title {
        file.insert("filename".into(), Value::String(title.clone()));
    }
    match &document.source {
        DocumentSource::Base64 { media_type, data } => {
            if document.title.is_none() {
                let filename = if media_type == "application/pdf" {
                    "document.pdf"
                } else {
                    "document.bin"
                };
                ctx.losses.synthesized(
                    join_path(path, "filename"),
                    format!(
                        "the Anthropic document had no title; `{filename}` was synthesized for the Responses file part"
                    ),
                    None,
                );
                file.insert("filename".into(), Value::String(filename.into()));
            }
            file.insert(
                "file_data".into(),
                Value::String(format!("data:{media_type};base64,{data}")),
            );
        }
        DocumentSource::PlainText { data } => {
            if document.title.is_none() {
                ctx.losses.synthesized(
                    join_path(path, "filename"),
                    "the Anthropic document had no title; `document.txt` was synthesized for the Responses file part",
                    None,
                );
                file.insert("filename".into(), Value::String("document.txt".into()));
            }
            file.insert(
                "file_data".into(),
                Value::String(format!(
                    "data:text/plain;base64,{}",
                    STANDARD.encode(data.as_bytes())
                )),
            );
        }
        DocumentSource::FileId(file_id) => {
            if crate::convert::capabilities::file_id_namespace_changes(ctx.from, ctx.to) {
                ctx.losses.approximated(
                    path,
                    "file_id is provider-scoped; the reference may not resolve on the target provider",
                    Some(&Value::String(file_id.clone())),
                );
            }
            file.insert("file_id".into(), Value::String(file_id.clone()));
        }
        DocumentSource::Url(url) => {
            file.insert("file_url".into(), Value::String(url.clone()));
        }
        DocumentSource::Content(blocks) => {
            ctx.losses.reordered(
                join_path(path, "source/content"),
                "Anthropic document content was flattened into separate Responses input content parts",
            );
            if document.title.is_some() {
                ctx.losses.dropped(
                    join_path(path, "title"),
                    "flattened document content has no filename field",
                    document
                        .title
                        .as_ref()
                        .map(|value| Value::String(value.clone()))
                        .as_ref(),
                );
            }
            if document.cache_control.is_some() {
                ctx.losses.dropped(
                    join_path(path, "cache_control"),
                    "flattened document content cannot carry the document-level cache breakpoint",
                    None,
                );
            }
            return encode_content_parts(blocks, &join_path(path, "source/content"), ctx);
        }
    }
    let mut part = Map::new();
    part.insert("type".into(), Value::String("input_file".into()));
    for (key, value) in file {
        part.insert(key, value);
    }
    if let Some(cache) = &document.cache_control {
        part.insert(
            "prompt_cache_breakpoint".into(),
            encode_cache_breakpoint(cache, &join_path(path, "cache_control"), ctx),
        );
    }
    vec![Value::Object(part)]
}

/// Encode a tool result output as a string when it is a single plain text
/// block, or as an array of input content parts otherwise.
pub(crate) fn encode_tool_output(blocks: &[Block], path: &str, ctx: &mut Ctx<'_>) -> Value {
    match plain_text_content(blocks) {
        Some(text) => Value::String(text.to_owned()),
        None => Value::Array(encode_content_parts(blocks, path, ctx)),
    }
}
