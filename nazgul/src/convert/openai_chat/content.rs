use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::{
    Error,
    convert::{infer_media_type_hint, is_image_media_type},
    ir::{
        AudioBlock, Block, CacheControl, CacheTtl, DocumentBlock, DocumentSource, ImageBlock,
        ImageSource, RefusalBlock, TextBlock, ToolResultBlock, ToolUseBlock,
    },
    util::{Ctx, as_array, as_object, as_str, get_string, join_path, type_name},
};

pub(crate) const USER_PART_KEYS: &[&str] = &[
    "type",
    "text",
    "image_url",
    "input_audio",
    "file",
    "prompt_cache_breakpoint",
];
// `index` is a DeepSeek extension on non-streaming tool calls; it carries no
// information beyond the array position.
pub(crate) const TOOL_CALL_KEYS: &[&str] = &["id", "type", "function", "custom", "index"];
pub(crate) const FUNCTION_CALL_KEYS: &[&str] = &["name", "arguments"];
const TEXT_PART_KEYS: &[&str] = &["type", "text", "prompt_cache_breakpoint"];

fn decode_text_fields(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<TextBlock, Error> {
    let text = as_str(
        map.get("text")
            .ok_or_else(|| ctx.invalid(path, "text part is missing `text`"))?,
        &join_path(path, "text"),
        ctx,
    )?;
    Ok(TextBlock {
        text: text.to_owned(),
        cache_control: decode_cache_breakpoint(map, path, ctx)?,
        citations: Vec::new(),
        annotations: Vec::new(),
        annotations_path: String::new(),
        logprobs: Vec::new(),
        logprobs_path: String::new(),
        source_path: path.to_owned(),
    })
}

pub(crate) fn decode_user_content(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    if let Some(text) = value.as_str() {
        return Ok(vec![Block::Text(TextBlock {
            text: text.to_owned(),
            source_path: path.to_owned(),
            ..Default::default()
        })]);
    }
    let parts = as_array(value, path, ctx)?;
    let mut blocks = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if let Some(block) = decode_user_part(part, &join_path(path, &index.to_string()), ctx)? {
            blocks.push(block);
        }
    }
    Ok(blocks)
}

pub(crate) fn decode_assistant_content(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    if let Some(text) = value.as_str() {
        return Ok(vec![Block::Text(TextBlock {
            text: text.to_owned(),
            source_path: path.to_owned(),
            ..Default::default()
        })]);
    }
    let parts = as_array(value, path, ctx)?;
    let mut blocks = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let part_path = join_path(path, &index.to_string());
        let map = as_object(part, &part_path, ctx)?;
        let kind = as_str(
            map.get("type")
                .ok_or_else(|| ctx.invalid(&part_path, "missing content part type"))?,
            &join_path(&part_path, "type"),
            ctx,
        )?;
        match kind {
            "text" => {
                blocks.push(Block::Text(decode_text_fields(map, &part_path, ctx)?));
                ctx.unknown_fields(map, TEXT_PART_KEYS, &part_path);
            }
            "refusal" => {
                let text = as_str(
                    map.get("refusal").ok_or_else(|| {
                        ctx.invalid(&part_path, "refusal part is missing `refusal`")
                    })?,
                    &join_path(&part_path, "refusal"),
                    ctx,
                )?;
                blocks.push(Block::Refusal(RefusalBlock {
                    text: text.to_owned(),
                    source_path: part_path.clone(),
                }));
                ctx.unknown_fields(map, &["type", "refusal"], &part_path);
            }
            other => {
                ctx.losses.dropped(
                    &part_path,
                    format!("unknown assistant content part type `{other}`"),
                    Some(part),
                );
            }
        }
    }
    Ok(blocks)
}

pub(crate) fn decode_tool_content(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(text) => Ok(vec![Block::Text(TextBlock {
            text: text.clone(),
            source_path: path.to_owned(),
            ..Default::default()
        })]),
        Value::Array(parts) => {
            let mut blocks = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                let part_path = join_path(path, &index.to_string());
                let map = as_object(part, &part_path, ctx)?;
                let kind = as_str(
                    map.get("type")
                        .ok_or_else(|| ctx.invalid(&part_path, "missing content part type"))?,
                    &join_path(&part_path, "type"),
                    ctx,
                )?;
                if kind == "text" {
                    blocks.push(Block::Text(decode_text_fields(map, &part_path, ctx)?));
                    ctx.unknown_fields(map, TEXT_PART_KEYS, &part_path);
                } else {
                    ctx.losses.dropped(
                        part_path,
                        format!("OpenAI tool messages only support text parts, found `{kind}`"),
                        Some(part),
                    );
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

pub(crate) fn decode_text_content(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<TextBlock>, Error> {
    match value {
        Value::String(text) => Ok(vec![TextBlock {
            text: text.clone(),
            source_path: path.to_owned(),
            ..Default::default()
        }]),
        Value::Array(parts) => {
            let mut blocks = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                let part_path = join_path(path, &index.to_string());
                let map = as_object(part, &part_path, ctx)?;
                let kind = as_str(
                    map.get("type")
                        .ok_or_else(|| ctx.invalid(&part_path, "missing content part type"))?,
                    &join_path(&part_path, "type"),
                    ctx,
                )?;
                if kind != "text" {
                    ctx.losses.dropped(
                        part_path,
                        format!("only text parts are supported here, found `{kind}`"),
                        Some(part),
                    );
                    continue;
                }
                blocks.push(decode_text_fields(map, &part_path, ctx)?);
                ctx.unknown_fields(map, TEXT_PART_KEYS, &part_path);
            }
            Ok(blocks)
        }
        Value::Null => Err(ctx.invalid(path, "content must not be null")),
        other => Err(ctx.invalid(
            path,
            format!("expected string or array, found {}", type_name(other)),
        )),
    }
}

fn decode_user_part(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Option<Block>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = as_str(
        map.get("type")
            .ok_or_else(|| ctx.invalid(path, "missing content part type"))?,
        &join_path(path, "type"),
        ctx,
    )?;
    let block = match kind {
        "text" => Some(Block::Text(decode_text_fields(map, path, ctx)?)),
        "image_url" => {
            let image = as_object(
                map.get("image_url")
                    .ok_or_else(|| ctx.invalid(path, "image part is missing `image_url`"))?,
                &join_path(path, "image_url"),
                ctx,
            )?;
            let url = as_str(
                image
                    .get("url")
                    .ok_or_else(|| ctx.invalid(path, "image_url is missing `url`"))?,
                &join_path(path, "image_url/url"),
                ctx,
            )?;
            let detail = get_string(image, "detail", &join_path(path, "image_url"), ctx)?;
            ctx.unknown_fields(image, &["url", "detail"], &join_path(path, "image_url"));
            let source = match parse_data_url(url) {
                Some((media_type, data)) => {
                    if !is_image_media_type(media_type) {
                        ctx.losses.invalid(
                            join_path(path, "image_url/url"),
                            format!("image data URL has the non-image media type `{media_type}`"),
                            Some(&Value::String(url.to_owned())),
                        );
                        return Ok(None);
                    }
                    ImageSource::Base64 {
                        media_type: media_type.to_owned(),
                        data: data.to_owned(),
                    }
                }
                None => ImageSource::Url(url.to_owned()),
            };
            Some(Block::Image(ImageBlock {
                source,
                detail,
                cache_control: decode_cache_breakpoint(map, path, ctx)?,
                transformations: None,
                source_path: path.to_owned(),
            }))
        }
        "input_audio" => {
            let audio = as_object(
                map.get("input_audio")
                    .ok_or_else(|| ctx.invalid(path, "audio part is missing `input_audio`"))?,
                &join_path(path, "input_audio"),
                ctx,
            )?;
            let data = as_str(
                audio
                    .get("data")
                    .ok_or_else(|| ctx.invalid(path, "input_audio is missing `data`"))?,
                &join_path(path, "input_audio/data"),
                ctx,
            )?;
            let format = as_str(
                audio
                    .get("format")
                    .ok_or_else(|| ctx.invalid(path, "input_audio is missing `format`"))?,
                &join_path(path, "input_audio/format"),
                ctx,
            )?;
            ctx.unknown_fields(audio, &["data", "format"], &join_path(path, "input_audio"));
            if map.get("prompt_cache_breakpoint").is_some() {
                ctx.losses.dropped(
                    join_path(path, "prompt_cache_breakpoint"),
                    "audio content cannot carry an Anthropic cache breakpoint",
                    map.get("prompt_cache_breakpoint"),
                );
            }
            Some(Block::Audio(AudioBlock {
                data: data.to_owned(),
                format: format.to_owned(),
                source_path: path.to_owned(),
            }))
        }
        "file" => decode_file_part(map, path, ctx)?,
        other => {
            ctx.losses.dropped(
                path,
                format!("unknown user content part type `{other}`"),
                Some(value),
            );
            None
        }
    };
    ctx.unknown_fields(map, USER_PART_KEYS, path);
    Ok(block)
}

fn decode_file_part(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Block>, Error> {
    let file = as_object(
        map.get("file")
            .ok_or_else(|| ctx.invalid(path, "file part is missing `file`"))?,
        &join_path(path, "file"),
        ctx,
    )?;
    let filename = get_string(file, "filename", &join_path(path, "file"), ctx)?;
    let file_data = get_string(file, "file_data", &join_path(path, "file"), ctx)?;
    let file_id = get_string(file, "file_id", &join_path(path, "file"), ctx)?;
    ctx.unknown_fields(
        file,
        &["filename", "file_data", "file_id"],
        &join_path(path, "file"),
    );
    let cache_control = decode_cache_breakpoint(map, path, ctx)?;

    if file_data.is_none() && file_id.is_none() {
        ctx.losses.invalid(
            path,
            "file part has neither `file_data` nor `file_id`",
            None,
        );
        return Ok(None);
    }
    if file_data.is_some() && file_id.is_some() {
        ctx.losses.dropped(
            join_path(path, "file/file_id"),
            "both `file_data` and `file_id` were supplied; `file_id` was ignored",
            file.get("file_id"),
        );
    }

    if let Some(file_id) = file_id.filter(|_| file_data.is_none()) {
        let media_type = infer_media_type_hint(filename.as_deref(), false);
        if media_type.as_deref().is_some_and(is_image_media_type) {
            return Ok(Some(Block::Image(ImageBlock {
                source: ImageSource::FileId(file_id),
                detail: None,
                cache_control,
                transformations: None,
                source_path: path.to_owned(),
            })));
        }
        if media_type.is_none() {
            ctx.losses.approximated(
                join_path(path, "file"),
                "file_id has no recognizable filename extension; it was treated as a document",
                None,
            );
        }
        return Ok(Some(Block::Document(DocumentBlock {
            source: DocumentSource::FileId(file_id),
            title: filename,
            context: None,
            citations_enabled: None,
            cache_control,
            source_path: path.to_owned(),
        })));
    }

    let Some(encoded) = file_data else {
        ctx.losses.invalid(path, "file part has no file data", None);
        return Ok(None);
    };
    // OpenAI `file_data` is a base64 data URL (`data:<mime>;base64,<data>`).
    // Bare base64 is accepted as a fallback, with the media type inferred from
    // the filename.
    let (media_type, data) = match parse_data_url(&encoded) {
        Some((media_type, data)) => (media_type.to_owned(), data.to_owned()),
        None => {
            ctx.losses.approximated(
                join_path(path, "file/file_data"),
                "file_data is not a data URL; the media type was inferred (Chat file parts are PDF-only when no filename is present)",
                None,
            );
            let media_type =
                infer_media_type_hint(filename.as_deref(), true).unwrap_or_else(|| {
                    if filename.is_none() {
                        "application/pdf".into()
                    } else {
                        "application/octet-stream".into()
                    }
                });
            (media_type, encoded)
        }
    };
    if is_image_media_type(&media_type) {
        return Ok(Some(Block::Image(ImageBlock {
            source: ImageSource::Base64 { media_type, data },
            detail: None,
            cache_control,
            transformations: None,
            source_path: path.to_owned(),
        })));
    }
    if media_type == "application/pdf" {
        return Ok(Some(Block::Document(DocumentBlock {
            source: DocumentSource::Base64 { media_type, data },
            title: filename,
            context: None,
            citations_enabled: None,
            cache_control,
            source_path: path.to_owned(),
        })));
    }
    if crate::convert::capabilities::is_text_media_type(&media_type) {
        if media_type != "text/plain" {
            ctx.losses.approximated(
                join_path(path, "file/file_data"),
                format!("text document media type `{media_type}` mapped to `text/plain`"),
                None,
            );
        }
        match STANDARD.decode(data.as_bytes()) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    return Ok(Some(Block::Document(DocumentBlock {
                        source: DocumentSource::PlainText { data: text },
                        title: filename,
                        context: None,
                        citations_enabled: None,
                        cache_control,
                        source_path: path.to_owned(),
                    })));
                }
                Err(error) => {
                    ctx.losses.invalid(
                        join_path(path, "file/file_data"),
                        format!("text file is not valid UTF-8: {error}"),
                        None,
                    );
                }
            },
            Err(error) => {
                ctx.losses.invalid(
                    join_path(path, "file/file_data"),
                    format!("file_data is not valid base64: {error}"),
                    None,
                );
            }
        }
        return Ok(None);
    }
    // Keep non-PDF binary documents in the IR: a Responses target can still
    // represent them as `input_file`; Chat and Anthropic encoders report the
    // target-specific loss when they cannot.
    Ok(Some(Block::Document(DocumentBlock {
        source: DocumentSource::Base64 { media_type, data },
        title: filename,
        context: None,
        citations_enabled: None,
        cache_control,
        source_path: path.to_owned(),
    })))
}

pub(crate) fn decode_tool_calls(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Block>, Error> {
    let calls = as_array(value, path, ctx)?;
    let mut blocks = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        let call_path = join_path(path, &index.to_string());
        let map = as_object(call, &call_path, ctx)?;
        let id = as_str(
            map.get("id")
                .ok_or_else(|| ctx.invalid(&call_path, "tool call is missing `id`"))?,
            &join_path(&call_path, "id"),
            ctx,
        )?;
        let kind = get_string(map, "type", &call_path, ctx)?.unwrap_or_else(|| "function".into());
        match kind.as_str() {
            "function" => {
                let function = as_object(
                    map.get("function").ok_or_else(|| {
                        ctx.invalid(&call_path, "tool call is missing `function`")
                    })?,
                    &join_path(&call_path, "function"),
                    ctx,
                )?;
                let name = get_string(function, "name", &join_path(&call_path, "function"), ctx)?
                    .ok_or_else(|| ctx.invalid(&call_path, "function is missing `name`"))?;
                let arguments = get_string(
                    function,
                    "arguments",
                    &join_path(&call_path, "function"),
                    ctx,
                )?
                .unwrap_or_default();
                ctx.unknown_fields(
                    function,
                    FUNCTION_CALL_KEYS,
                    &join_path(&call_path, "function"),
                );
                let input = crate::util::decode_tool_arguments(
                    &arguments,
                    &join_path(&call_path, "function/arguments"),
                    ctx,
                );
                blocks.push(Block::ToolUse(ToolUseBlock {
                    id: id.to_owned(),
                    name,
                    raw_arguments: Some(arguments.clone()),
                    input,
                    custom_input: None,
                    cache_control: None,
                    caller: None,
                    toolset_name: None,
                    source_path: call_path.clone(),
                }));
            }
            "custom" => {
                let custom_path = join_path(&call_path, "custom");
                let custom = as_object(
                    map.get("custom").ok_or_else(|| {
                        ctx.invalid(&call_path, "custom tool call is missing `custom`")
                    })?,
                    &custom_path,
                    ctx,
                )?;
                let name = crate::util::required_string(custom, "name", &custom_path, ctx)?;
                let raw_input = get_string(custom, "input", &custom_path, ctx)?.unwrap_or_default();
                ctx.unknown_fields(custom, &["name", "input"], &custom_path);
                blocks.push(Block::ToolUse(ToolUseBlock {
                    id: id.to_owned(),
                    name,
                    input: json!({"input": raw_input}),
                    raw_arguments: None,
                    custom_input: Some(raw_input),
                    cache_control: None,
                    caller: None,
                    toolset_name: None,
                    source_path: call_path.clone(),
                }));
            }
            other => {
                ctx.dropped_tool_ids.insert(id.to_owned());
                ctx.losses.dropped(
                    &call_path,
                    format!("unknown tool call type `{other}`"),
                    Some(call),
                );
            }
        }
        ctx.unknown_fields(map, TOOL_CALL_KEYS, &call_path);
    }
    Ok(blocks)
}

pub(crate) fn decode_legacy_function_call(
    value: &Value,
    path: &str,
    id: String,
    ctx: &mut Ctx<'_>,
) -> Result<Block, Error> {
    let map = as_object(value, path, ctx)?;
    ctx.losses.synthesized(
        join_path(path, "id"),
        "legacy OpenAI `function_call` has no call id; a deterministic synthetic id was generated",
        None,
    );
    let name = get_string(map, "name", path, ctx)?
        .ok_or_else(|| ctx.invalid(path, "legacy function_call is missing `name`"))?;
    let arguments = get_string(map, "arguments", path, ctx)?.unwrap_or_default();
    ctx.unknown_fields(map, FUNCTION_CALL_KEYS, path);
    let input = crate::util::decode_tool_arguments(&arguments, &join_path(path, "arguments"), ctx);
    ctx.losses.approximated(
        path,
        format!(
            "legacy OpenAI `function_call` mapped to a {} tool_use block",
            ctx.to
        ),
        None,
    );
    Ok(Block::ToolUse(ToolUseBlock {
        id,
        name,
        raw_arguments: Some(arguments.clone()),
        input,
        custom_input: None,
        cache_control: None,
        caller: None,
        toolset_name: None,
        source_path: path.to_owned(),
    }))
}

pub(crate) fn decode_cache_breakpoint(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<CacheControl>, Error> {
    let Some(value) = map.get("prompt_cache_breakpoint") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let breakpoint = as_object(value, &join_path(path, "prompt_cache_breakpoint"), ctx)?;
    if let Some(mode) = get_string(
        breakpoint,
        "mode",
        &join_path(path, "prompt_cache_breakpoint"),
        ctx,
    )? && mode != "explicit"
    {
        ctx.losses.invalid(
            join_path(path, "prompt_cache_breakpoint/mode"),
            format!("OpenAI prompt cache breakpoint mode must be `explicit`, found `{mode}`"),
            breakpoint.get("mode"),
        );
    }
    let ttl = match get_string(
        breakpoint,
        "ttl",
        &join_path(path, "prompt_cache_breakpoint"),
        ctx,
    )? {
        Some(ttl) if ttl == "30m" => Some(CacheTtl::ThirtyMinutes),
        Some(ttl) if ttl == "12h" => Some(CacheTtl::TwelveHours),
        Some(other) => {
            ctx.losses.dropped(
                join_path(path, "prompt_cache_breakpoint/ttl"),
                format!("unknown OpenAI cache TTL `{other}`"),
                breakpoint.get("ttl"),
            );
            None
        }
        None => None,
    };
    ctx.unknown_fields(
        breakpoint,
        &["mode", "ttl"],
        &join_path(path, "prompt_cache_breakpoint"),
    );
    Ok(Some(CacheControl {
        ttl,
        source_path: Some(join_path(path, "prompt_cache_breakpoint")),
    }))
}

pub(crate) fn encode_cache_breakpoint(
    cache: &CacheControl,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    crate::convert::cache_control_to_openai(cache, path, ctx)
}

pub(crate) fn encode_text_part(block: &TextBlock, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let mut part = Map::new();
    part.insert("type".into(), Value::String("text".into()));
    part.insert("text".into(), Value::String(block.text.clone()));
    if let Some(cache) = &block.cache_control {
        part.insert(
            "prompt_cache_breakpoint".into(),
            encode_cache_breakpoint(cache, &join_path(path, "cache_control"), ctx),
        );
    }
    Value::Object(part)
}

/// Source field name of a cache breakpoint in the source protocol.
fn cache_source_field(ctx: &Ctx<'_>) -> &'static str {
    match ctx.from {
        crate::Format::AnthropicMessages => "cache_control",
        crate::Format::OpenAiResponses | crate::Format::OpenAiChatCompletions => {
            "prompt_cache_breakpoint"
        }
    }
}

pub(crate) fn encode_user_block(block: &Block, path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    let path = block.source_path_or(path);
    match block {
        Block::Text(text) => {
            if !text.citations.is_empty() {
                ctx.losses.dropped(
                    join_path(path, "citations"),
                    "OpenAI Chat Completions has no text citation field",
                    None,
                );
            }
            if !text.annotations.is_empty() {
                let annotations_path = if text.annotations_path.is_empty() {
                    join_path(path, "annotations")
                } else {
                    text.annotations_path.clone()
                };
                ctx.losses.dropped(
                    annotations_path,
                    "OpenAI Chat Completions user content has no annotation field",
                    Some(&Value::Array(text.annotations.clone())),
                );
            }
            vec![encode_text_part(text, path, ctx)]
        }
        Block::Image(image) => {
            if let Some(transformations) = &image.transformations {
                ctx.losses.dropped(
                    join_path(path, "transformations"),
                    "OpenAI has no image transformations field",
                    Some(transformations),
                );
            }
            let mut part = Map::new();
            match &image.source {
                ImageSource::Base64 { media_type, data } => {
                    if !is_image_media_type(media_type) {
                        ctx.losses.invalid(
                            join_path(path, "source/media_type"),
                            format!("unsupported Anthropic image media type `{media_type}`"),
                            None,
                        );
                        return Vec::new();
                    }
                    let mut object = Map::new();
                    object.insert(
                        "url".into(),
                        Value::String(format!("data:{media_type};base64,{data}")),
                    );
                    if let Some(detail) = &image.detail {
                        object.insert("detail".into(), Value::String(detail.clone()));
                    }
                    part.insert("type".into(), Value::String("image_url".into()));
                    part.insert("image_url".into(), Value::Object(object));
                }
                ImageSource::Url(url) => {
                    let mut object = Map::new();
                    object.insert("url".into(), Value::String(url.clone()));
                    if let Some(detail) = &image.detail {
                        object.insert("detail".into(), Value::String(detail.clone()));
                    }
                    part.insert("type".into(), Value::String("image_url".into()));
                    part.insert("image_url".into(), Value::Object(object));
                }
                ImageSource::FileId(file_id) => {
                    ctx.losses.dropped(
                        path,
                        "OpenAI Chat Completions image parts have no `file_id` source; the image reference was dropped",
                        Some(&Value::String(file_id.clone())),
                    );
                    return Vec::new();
                }
            }
            if let Some(cache) = &image.cache_control {
                part.insert(
                    "prompt_cache_breakpoint".into(),
                    encode_cache_breakpoint(cache, &join_path(path, cache_source_field(ctx)), ctx),
                );
            }
            vec![Value::Object(part)]
        }
        Block::Document(document) => encode_document_part(document, path, ctx),
        Block::Audio(audio) => {
            let mut object = Map::new();
            object.insert("data".into(), Value::String(audio.data.clone()));
            object.insert("format".into(), Value::String(audio.format.clone()));
            let mut part = Map::new();
            part.insert("type".into(), Value::String("input_audio".into()));
            part.insert("input_audio".into(), Value::Object(object));
            vec![Value::Object(part)]
        }
        Block::ToolUse(_)
        | Block::ToolResult(_)
        | Block::Thinking(_)
        | Block::RedactedThinking(_)
        | Block::Refusal(_) => {
            ctx.losses.dropped(
                path,
                "this block type cannot appear in an OpenAI user message",
                None,
            );
            Vec::new()
        }
        Block::Opaque(opaque) => {
            ctx.losses.dropped(
                path,
                format!(
                    "Anthropic `{}` block has no OpenAI Chat Completions representation",
                    opaque.block_type
                ),
                Some(&opaque.value),
            );
            Vec::new()
        }
    }
}

fn encode_document_part(document: &DocumentBlock, path: &str, ctx: &mut Ctx<'_>) -> Vec<Value> {
    if document.context.is_some() {
        ctx.losses.dropped(
            join_path(path, "context"),
            "OpenAI file parts have no document context field",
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
            "OpenAI file parts have no citation configuration",
            None,
        );
    }
    let mut file = Map::new();
    if let Some(title) = &document.title {
        file.insert("filename".into(), Value::String(title.clone()));
    }
    match &document.source {
        DocumentSource::Base64 { media_type, data } => {
            if !crate::convert::capabilities::is_pdf_media_type(media_type) {
                if crate::convert::capabilities::is_text_media_type(media_type) {
                    match STANDARD.decode(data.as_bytes()) {
                        Ok(bytes) => match String::from_utf8(bytes) {
                            Ok(text) => {
                                ctx.losses.approximated(
                                    path,
                                    "the target represents a text document as a text content part; file metadata was dropped",
                                    None,
                                );
                                let mut part = Map::new();
                                part.insert("type".into(), Value::String("text".into()));
                                part.insert("text".into(), Value::String(text));
                                return vec![Value::Object(part)];
                            }
                            Err(error) => ctx.losses.invalid(
                                join_path(path, "source/data"),
                                format!("text file is not valid UTF-8: {error}"),
                                None,
                            ),
                        },
                        Err(error) => ctx.losses.invalid(
                            join_path(path, "source/data"),
                            format!("file data is not valid base64: {error}"),
                            None,
                        ),
                    }
                }
                ctx.losses.dropped(
                    path,
                    "OpenAI Chat Completions accepts only PDF files as file content parts; the non-PDF document was dropped",
                    Some(&Value::String(media_type.clone())),
                );
                return Vec::new();
            }
            let filename = match &document.title {
                Some(title) => title.clone(),
                None => {
                    let filename = "document.pdf";
                    ctx.losses.synthesized(
                        join_path(path, "filename"),
                        "the document had no title; `document.pdf` was synthesized for the OpenAI file part",
                        None,
                    );
                    filename.into()
                }
            };
            file.insert("filename".into(), Value::String(filename));
            file.insert(
                "file_data".into(),
                Value::String(format!("data:{media_type};base64,{data}")),
            );
        }
        DocumentSource::PlainText { data } => {
            // Chat Completions accepts only PDF file parts. Text documents are
            // representable as ordinary text content; file metadata is lost.
            ctx.losses.approximated(
                path,
                "the target represents a text document as a text content part; file metadata was dropped",
                None,
            );
            let mut part = Map::new();
            part.insert("type".into(), Value::String("text".into()));
            part.insert("text".into(), Value::String(data.clone()));
            if let Some(cache) = &document.cache_control {
                part.insert(
                    "prompt_cache_breakpoint".into(),
                    encode_cache_breakpoint(cache, &join_path(path, cache_source_field(ctx)), ctx),
                );
            }
            return vec![Value::Object(part)];
        }
        DocumentSource::FileId(file_id) => {
            if crate::convert::capabilities::file_id_namespace_changes(ctx.from, ctx.to) {
                ctx.losses.approximated(
                    path,
                    "file_id is provider-scoped; the reference may not resolve on the target provider",
                    Some(&Value::String(file_id.clone())),
                );
            }
            match &document.title {
                Some(title) if !crate::convert::capabilities::is_pdf_filename(title) => {
                    ctx.losses.dropped(
                        path,
                        "OpenAI Chat Completions accepts only PDF files as file parts; the non-PDF file reference was dropped",
                        Some(&Value::String(file_id.clone())),
                    );
                    return Vec::new();
                }
                Some(_) => {}
                None => ctx.losses.approximated(
                    path,
                    "OpenAI Chat Completions accepts only PDF file parts and the file type is unknown; the file reference was kept",
                    None,
                ),
            }
            file.insert("file_id".into(), Value::String(file_id.clone()));
        }
        DocumentSource::Url(url) => {
            ctx.losses.dropped(
                join_path(
                    path,
                    crate::convert::capabilities::document_url_field(ctx.from),
                ),
                "OpenAI Chat Completions has no URL document source",
                Some(&Value::String(url.clone())),
            );
            return Vec::new();
        }
        DocumentSource::Content(blocks) => {
            ctx.losses.reordered(
                join_path(path, "source/content"),
                "Anthropic document content was flattened into separate OpenAI user content parts",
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
            let mut parts = Vec::new();
            for (index, block) in blocks.iter().enumerate() {
                parts.extend(encode_user_block(
                    block,
                    &join_path(&join_path(path, "source/content"), &index.to_string()),
                    ctx,
                ));
            }
            return parts;
        }
    }
    let mut part = Map::new();
    part.insert("type".into(), Value::String("file".into()));
    part.insert("file".into(), Value::Object(file));
    if let Some(cache) = &document.cache_control {
        part.insert(
            "prompt_cache_breakpoint".into(),
            encode_cache_breakpoint(cache, &join_path(path, cache_source_field(ctx)), ctx),
        );
    }
    vec![Value::Object(part)]
}

#[derive(Default)]
pub(crate) struct AssistantPayload<'a> {
    pub text_blocks: Vec<&'a TextBlock>,
    pub refusal: Option<String>,
    pub tool_calls: Vec<Value>,
    pub reasoning: Option<String>,
}

pub(crate) fn encode_assistant_blocks<'a>(
    blocks: &'a [Block],
    path: &str,
    ctx: &mut Ctx<'_>,
) -> AssistantPayload<'a> {
    let mut payload = AssistantPayload::default();
    let mut seen_tool = false;
    let mut seen_text = false;
    let mut text_after_tool = false;
    let mut thinking_after_text_or_tool = false;
    for (index, block) in blocks.iter().enumerate() {
        let fallback = join_path(path, &index.to_string());
        let block_path = block.source_path_or(&fallback);
        match block {
            Block::Text(text) => {
                if seen_tool {
                    text_after_tool = true;
                }
                seen_text = true;
                if !text.citations.is_empty() {
                    ctx.losses.dropped(
                        join_path(block_path, "citations"),
                        "OpenAI assistant messages have no citations field",
                        None,
                    );
                }
                payload.text_blocks.push(text);
            }
            Block::Refusal(refusal) => {
                if let Some(existing) = &mut payload.refusal {
                    ctx.losses.approximated(
                        block_path,
                        "multiple refusal parts were joined with a newline; part boundaries were lost",
                        None,
                    );
                    existing.push('\n');
                    existing.push_str(&refusal.text);
                } else {
                    payload.refusal = Some(refusal.text.clone());
                }
            }
            Block::Thinking(thinking) => {
                if seen_text || seen_tool {
                    thinking_after_text_or_tool = true;
                }
                if crate::convert::thinking_field(ctx.options).is_none() {
                    ctx.losses.dropped(
                        block_path,
                        "thinking content was discarded because the OpenAI reasoning field is disabled",
                        None,
                    );
                    continue;
                }
                if thinking
                    .signature
                    .as_deref()
                    .is_some_and(|signature| !signature.is_empty())
                {
                    let field = match ctx.from {
                        crate::Format::OpenAiResponses => "encrypted_content",
                        _ => "signature",
                    };
                    ctx.losses.dropped(
                        join_path(block_path, field),
                        "OpenAI Chat Completions has no thinking signature field",
                        None,
                    );
                }
                if !thinking.text.is_empty() {
                    match &mut payload.reasoning {
                        Some(reasoning) => {
                            ctx.losses.approximated(
                                path,
                                "multiple thinking blocks were concatenated into one OpenAI reasoning field; block boundaries were dropped",
                                None,
                            );
                            reasoning.push('\n');
                            reasoning.push_str(&thinking.text);
                        }
                        None => payload.reasoning = Some(thinking.text.clone()),
                    }
                }
            }
            Block::ToolUse(tool) => {
                seen_tool = true;
                if tool.cache_control.is_some() {
                    ctx.losses.dropped(
                        join_path(block_path, "cache_control"),
                        "OpenAI tool calls cannot carry a cache breakpoint",
                        None,
                    );
                }
                if tool.caller.is_some() {
                    ctx.losses.dropped(
                        join_path(block_path, "caller"),
                        "OpenAI tool calls have no caller field",
                        tool.caller.as_ref(),
                    );
                }
                if tool.toolset_name.is_some() {
                    ctx.losses.dropped(
                        join_path(block_path, "toolset_name"),
                        "OpenAI tool calls have no toolset field",
                        None,
                    );
                }
                if let Some(raw_input) = &tool.custom_input {
                    let mut custom = Map::new();
                    // Chat Completions custom tool names are unconstrained.
                    custom.insert("name".into(), Value::String(tool.name.clone()));
                    custom.insert("input".into(), Value::String(raw_input.clone()));
                    let mut call = Map::new();
                    call.insert("id".into(), Value::String(tool.id.clone()));
                    call.insert("type".into(), Value::String("custom".into()));
                    call.insert("custom".into(), Value::Object(custom));
                    payload.tool_calls.push(Value::Object(call));
                    continue;
                }
                let arguments = tool.arguments_string();
                let name = crate::util::sanitize_openai_chat_function_name(
                    &tool.name,
                    &join_path(block_path, "name"),
                    ctx,
                );
                let mut function = Map::new();
                function.insert("name".into(), Value::String(name));
                function.insert("arguments".into(), Value::String(arguments));
                let mut call = Map::new();
                call.insert("id".into(), Value::String(tool.id.clone()));
                call.insert("type".into(), Value::String("function".into()));
                call.insert("function".into(), Value::Object(function));
                payload.tool_calls.push(Value::Object(call));
            }
            Block::RedactedThinking(redacted) => {
                ctx.losses.dropped(
                    block_path,
                    "redacted thinking has no OpenAI Chat Completions representation",
                    Some(&Value::String(redacted.data.clone())),
                );
            }
            Block::Opaque(opaque) => {
                ctx.losses.dropped(
                    block_path,
                    format!(
                        "Anthropic `{}` content block has no OpenAI Chat Completions representation",
                        opaque.block_type
                    ),
                    Some(&opaque.value),
                );
            }
            Block::Image(_) | Block::Document(_) | Block::Audio(_) | Block::ToolResult(_) => {
                ctx.losses.dropped(
                    block_path,
                    "this block type cannot appear in an OpenAI assistant message",
                    None,
                );
            }
        }
    }
    if text_after_tool {
        ctx.losses.reordered(
            path,
            "text after a tool_use block cannot preserve its ordering relative to tool calls in an OpenAI message",
        );
    }
    if thinking_after_text_or_tool {
        ctx.losses.reordered(
            path,
            "thinking after text or tool_use cannot preserve its ordering in the OpenAI reasoning field",
        );
    }
    payload
}

pub(crate) fn encode_tool_result_message(
    result: &ToolResultBlock,
    fallback_path: &str,
    ctx: &mut Ctx<'_>,
) -> Value {
    let path = result.source_path_or(fallback_path);
    if result.is_error == Some(true) && !result.source_path.is_empty() {
        ctx.losses.dropped(
            join_path(path, "is_error"),
            "OpenAI tool messages have no `is_error` field",
            None,
        );
    }
    if result.toolset_name.is_some() {
        ctx.losses.dropped(
            join_path(path, "toolset_name"),
            "OpenAI tool messages have no toolset field",
            None,
        );
    }
    let mut parts = Vec::new();
    let mut all_text = true;
    for (index, block) in result.content.iter().enumerate() {
        let fallback = join_path(&join_path(path, "content"), &index.to_string());
        let block_path = block.source_path_or(&fallback);
        match block {
            Block::Text(text) => {
                if !text.citations.is_empty() {
                    ctx.losses.dropped(
                        join_path(block_path, "citations"),
                        "OpenAI tool messages have no citations field",
                        None,
                    );
                }
                parts.push(encode_text_part(text, block_path, ctx));
            }
            Block::Document(document) => {
                if document.cache_control.is_some() {
                    ctx.losses.dropped(
                        join_path(block_path, "cache_control"),
                        "OpenAI tool messages cannot carry a document cache breakpoint",
                        None,
                    );
                }
                match &document.source {
                    DocumentSource::PlainText { data } => {
                        ctx.losses.approximated(
                            block_path,
                            "text document flattened into a tool message text part; file metadata was dropped",
                            None,
                        );
                        parts.push(json!({"type": "text", "text": data}));
                    }
                    DocumentSource::Base64 { media_type, data }
                        if crate::convert::capabilities::is_text_media_type(media_type) =>
                    {
                        let decoded = STANDARD
                            .decode(data)
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok());
                        match decoded {
                            Some(text) => {
                                ctx.losses.approximated(
                                    block_path,
                                    "text document flattened into a tool message text part; file metadata was dropped",
                                    None,
                                );
                                parts.push(json!({"type": "text", "text": text}));
                            }
                            None => {
                                all_text = false;
                                ctx.losses.invalid(
                                    join_path(block_path, "file/file_data"),
                                    "text document data is not valid UTF-8 base64; the document was dropped",
                                    None,
                                );
                            }
                        }
                    }
                    DocumentSource::Content(blocks) => {
                        ctx.losses.reordered(
                            join_path(block_path, "source/content"),
                            "document content was flattened into tool message text parts",
                        );
                        for (child_index, child) in blocks.iter().enumerate() {
                            let child_path = join_path(
                                &join_path(block_path, "source/content"),
                                &child_index.to_string(),
                            );
                            match child {
                                Block::Text(text) => {
                                    parts.push(encode_text_part(text, &child_path, ctx))
                                }
                                other => {
                                    all_text = false;
                                    ctx.losses.dropped(
                                        &child_path,
                                        format!(
                                            "OpenAI tool messages only support text content; dropped {}",
                                            other.kind_name()
                                        ),
                                        None,
                                    );
                                }
                            }
                        }
                    }
                    _ => {
                        all_text = false;
                        ctx.losses.dropped(
                            block_path,
                            "OpenAI tool messages only support text documents; the document was dropped",
                            None,
                        );
                    }
                }
            }
            other => {
                all_text = false;
                ctx.losses.dropped(
                    block_path,
                    format!(
                        "OpenAI tool messages only support text content; dropped {}",
                        other.kind_name()
                    ),
                    None,
                );
            }
        }
    }
    if let Some(cache) = &result.cache_control {
        let representable = all_text
            && !parts.is_empty()
            && parts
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
                    encode_cache_breakpoint(cache, &cache_path, ctx),
                );
            }
        } else {
            ctx.losses.dropped(
                join_path(path, "cache_control"),
                "OpenAI tool messages cannot carry a cache breakpoint at this content position; it was dropped",
                None,
            );
        }
    }
    let content = if parts.is_empty() {
        Value::String(String::new())
    } else if all_text && parts.len() == 1 && parts[0].get("prompt_cache_breakpoint").is_none() {
        parts[0]
            .as_object_mut()
            .and_then(|part| part.remove("text"))
            .unwrap_or_default()
    } else {
        Value::Array(parts)
    };
    let mut message = Map::new();
    message.insert("role".into(), Value::String("tool".into()));
    message.insert("content".into(), content);
    message.insert(
        "tool_call_id".into(),
        Value::String(result.tool_use_id.clone()),
    );
    Value::Object(message)
}

pub(crate) fn encode_system_content(blocks: &[TextBlock], path: &str, ctx: &mut Ctx<'_>) -> Value {
    if blocks.len() == 1 && blocks[0].cache_control.is_none() && blocks[0].citations.is_empty() {
        return Value::String(blocks[0].text.clone());
    }
    let mut parts = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let fallback = join_path(path, &index.to_string());
        let block_path = block.source_path_or(&fallback);
        if !block.citations.is_empty() {
            ctx.losses.dropped(
                join_path(block_path, "citations"),
                "OpenAI system messages have no citations field",
                None,
            );
        }
        parts.push(encode_text_part(block, block_path, ctx));
    }
    Value::Array(parts)
}

pub(crate) fn parse_data_url(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data") {
        return None;
    }
    let (meta, data) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let media_type = parts.next()?;
    let base64 = parts.any(|part| part.eq_ignore_ascii_case("base64"));
    base64.then_some((media_type, data))
}
