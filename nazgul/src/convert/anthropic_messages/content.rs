use serde_json::{Map, Value};

use crate::{
    Error,
    convert::{cache_control_to_anthropic, is_image_media_type},
    ir::{
        Block, CacheControl, CacheTtl, DocumentBlock, DocumentSource, ImageBlock, ImageSource,
        OpaqueBlock, RedactedThinkingBlock, TextBlock, ThinkingBlock, ToolResultBlock,
        ToolUseBlock,
    },
    util::{Ctx, as_array, as_object, get_bool, get_string, join_path, required_string},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockContext {
    RequestUser,
    RequestAssistant,
    RequestSystem,
    ResponseAssistant,
}

impl BlockContext {
    fn assistant(self) -> bool {
        matches!(
            self,
            BlockContext::RequestAssistant | BlockContext::ResponseAssistant
        )
    }
}

pub(crate) fn decode_cache_control(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<CacheControl>, Error> {
    let Some(value) = map.get("cache_control") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let cache_path = join_path(path, "cache_control");
    let cache = as_object(value, &cache_path, ctx)?;
    let kind = required_string(cache, "type", &cache_path, ctx)?;
    if kind != "ephemeral" {
        ctx.losses.invalid(
            &cache_path,
            format!("unknown Anthropic cache control type `{kind}`"),
            Some(value),
        );
        return Ok(None);
    }
    let ttl = match get_string(cache, "ttl", &cache_path, ctx)? {
        Some(ttl) if ttl == "5m" => Some(CacheTtl::FiveMinutes),
        Some(ttl) if ttl == "1h" => Some(CacheTtl::OneHour),
        Some(other) => {
            ctx.losses.dropped(
                join_path(&cache_path, "ttl"),
                format!("unknown Anthropic cache TTL `{other}`"),
                cache.get("ttl"),
            );
            None
        }
        None => None,
    };
    ctx.unknown_fields(cache, &["type", "ttl"], &cache_path);
    Ok(Some(CacheControl {
        ttl,
        source_path: Some(cache_path),
    }))
}

pub(crate) fn encode_cache_control(cache: &CacheControl, path: &str, ctx: &mut Ctx<'_>) -> Value {
    cache_control_to_anthropic(cache, path, ctx)
}

/// Source path of a cache breakpoint in the source protocol.
fn cache_source_path(ctx: &Ctx<'_>, path: &str) -> String {
    join_path(
        path,
        crate::util::source_field(
            ctx.from,
            "cache_control",
            "prompt_cache_breakpoint",
            "prompt_cache_breakpoint",
        ),
    )
}

fn decode_text_fields(
    map: &Map<String, Value>,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<TextBlock, Error> {
    let text = required_string(map, "text", path, ctx)?;
    let citations = match map.get("citations") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => as_array(value, &join_path(path, "citations"), ctx)?.clone(),
    };
    Ok(TextBlock {
        text,
        cache_control: decode_cache_control(map, path, ctx)?,
        citations,
        annotations: Vec::new(),
        annotations_path: String::new(),
        logprobs: Vec::new(),
        logprobs_path: String::new(),
        source_path: path.to_owned(),
    })
}

pub(crate) fn decode_text_block(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<Option<TextBlock>, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = get_string(map, "type", path, ctx)?.unwrap_or_else(|| "text".into());
    if kind != "text" {
        ctx.losses.dropped(
            path,
            format!("only text blocks are valid in this position, found `{kind}`"),
            Some(value),
        );
        return Ok(None);
    }
    let block = decode_text_fields(map, path, ctx)?;
    ctx.unknown_fields(map, &["type", "text", "cache_control", "citations"], path);
    Ok(Some(block))
}

pub(crate) fn decode_block(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<Block, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let block = match kind.as_str() {
        "text" => {
            let block = decode_text_fields(map, path, ctx)?;
            ctx.unknown_fields(map, &["type", "text", "cache_control", "citations"], path);
            Block::Text(block)
        }
        "image" => {
            let source = decode_image_source(
                map.get("source")
                    .ok_or_else(|| ctx.invalid(path, "image block is missing `source`"))?,
                &join_path(path, "source"),
                ctx,
            )?;
            // Documented no-op values (`null` and `{}`) mean no transformation.
            let transformations = map
                .get("transformations")
                .filter(|value| match value {
                    Value::Null => false,
                    Value::Object(object) => !object.is_empty(),
                    _ => true,
                })
                .cloned();
            let cache_control = decode_cache_control(map, path, ctx)?;
            ctx.unknown_fields(
                map,
                &["type", "source", "cache_control", "transformations"],
                path,
            );
            Block::Image(ImageBlock {
                source,
                detail: None,
                cache_control,
                transformations,
                source_path: path.to_owned(),
            })
        }
        "document" => {
            let source = decode_document_source(
                map.get("source")
                    .ok_or_else(|| ctx.invalid(path, "document block is missing `source`"))?,
                &join_path(path, "source"),
                ctx,
            )?;
            let title = get_string(map, "title", path, ctx)?;
            let context = get_string(map, "context", path, ctx)?;
            let citations_enabled = match map.get("citations") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let citations = as_object(value, &join_path(path, "citations"), ctx)?;
                    let enabled =
                        get_bool(citations, "enabled", &join_path(path, "citations"), ctx)?
                            .unwrap_or(false);
                    ctx.unknown_fields(citations, &["enabled"], &join_path(path, "citations"));
                    Some(enabled)
                }
            };
            let cache_control = decode_cache_control(map, path, ctx)?;
            ctx.unknown_fields(
                map,
                &[
                    "type",
                    "source",
                    "title",
                    "context",
                    "citations",
                    "cache_control",
                ],
                path,
            );
            Block::Document(DocumentBlock {
                source,
                title,
                context,
                citations_enabled,
                cache_control,
                source_path: path.to_owned(),
            })
        }
        "thinking" => {
            let text = required_string(map, "thinking", path, ctx)?;
            let signature = get_string(map, "signature", path, ctx)?;
            ctx.unknown_fields(map, &["type", "thinking", "signature"], path);
            Block::Thinking(ThinkingBlock {
                text,
                signature,
                source_path: path.to_owned(),
            })
        }
        "redacted_thinking" => {
            let data = required_string(map, "data", path, ctx)?;
            ctx.unknown_fields(map, &["type", "data"], path);
            Block::RedactedThinking(RedactedThinkingBlock {
                data,
                source_path: path.to_owned(),
            })
        }
        "tool_use" => {
            let id = required_string(map, "id", path, ctx)?;
            let name = required_string(map, "name", path, ctx)?;
            let input = map
                .get("input")
                .ok_or_else(|| ctx.invalid(path, "tool_use block is missing `input`"))?;
            let cache_control = decode_cache_control(map, path, ctx)?;
            let caller = map.get("caller").cloned();
            let toolset_name = get_string(map, "toolset_name", path, ctx)?;
            ctx.unknown_fields(
                map,
                &[
                    "type",
                    "id",
                    "name",
                    "input",
                    "cache_control",
                    "caller",
                    "toolset_name",
                ],
                path,
            );
            Block::ToolUse(ToolUseBlock {
                id,
                name,
                input: input.clone(),
                raw_arguments: None,
                custom_input: None,
                cache_control,
                caller,
                toolset_name,
                source_path: path.to_owned(),
            })
        }
        "tool_result" => {
            let tool_use_id = required_string(map, "tool_use_id", path, ctx)?;
            let content = match map.get("content") {
                None | Some(Value::Null) => Vec::new(),
                Some(value) => decode_tool_result_content(value, &join_path(path, "content"), ctx)?,
            };
            let is_error = get_bool(map, "is_error", path, ctx)?;
            let cache_control = decode_cache_control(map, path, ctx)?;
            let toolset_name = get_string(map, "toolset_name", path, ctx)?;
            ctx.unknown_fields(
                map,
                &[
                    "type",
                    "tool_use_id",
                    "content",
                    "is_error",
                    "cache_control",
                    "toolset_name",
                ],
                path,
            );
            Block::ToolResult(ToolResultBlock {
                tool_use_id,
                content,
                is_error,
                cache_control,
                toolset_name,
                source_path: path.to_owned(),
            })
        }
        "search_result" => {
            // The OpenAI protocols have no search-result block. Its text
            // passages are user-visible context, so flatten them into a text
            // block instead of dropping the whole block.
            let _source = get_string(map, "source", path, ctx)?;
            let _title = get_string(map, "title", path, ctx)?;
            let mut cache_control = decode_cache_control(map, path, ctx)?;
            ctx.unknown_fields(
                map,
                &[
                    "type",
                    "source",
                    "title",
                    "content",
                    "cache_control",
                    "citations",
                ],
                path,
            );
            let mut text = Vec::new();
            if let Some(content) = map.get("content").filter(|content| !content.is_null())
                && let Ok(blocks) = as_array(content, &join_path(path, "content"), ctx)
            {
                for (index, block) in blocks.iter().enumerate() {
                    let block_path = join_path(&join_path(path, "content"), &index.to_string());
                    match decode_text_block(block, &block_path, ctx) {
                        Ok(Some(block)) => {
                            if let Some(inner) = block.cache_control {
                                if cache_control.is_none() {
                                    cache_control = Some(inner);
                                } else {
                                    ctx.losses.dropped(
                                        &block_path,
                                        "multiple search_result cache breakpoints were collapsed onto the flattened text block",
                                        None,
                                    );
                                }
                            }
                            text.push(block.text);
                        }
                        Ok(None) => {}
                        Err(_) => ctx.losses.invalid(
                            &block_path,
                            "search_result text block is malformed; it was dropped",
                            Some(block),
                        ),
                    }
                }
            }
            ctx.losses.approximated(
                path,
                "Anthropic search_result was flattened to text; its source, title, and citation metadata have no target representation",
                Some(value),
            );
            if text.len() > 1 {
                ctx.losses.reordered(
                    path,
                    "multiple search_result text blocks were joined with newlines for the target protocol",
                );
            }
            Block::Text(TextBlock {
                text: text.join("\n"),
                cache_control,
                source_path: path.to_owned(),
                ..TextBlock::default()
            })
        }
        other => Block::Opaque(OpaqueBlock {
            block_type: other.to_owned(),
            value: value.clone(),
            source_path: path.to_owned(),
        }),
    };
    Ok(block)
}

fn decode_image_source(value: &Value, path: &str, ctx: &mut Ctx<'_>) -> Result<ImageSource, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let source = match kind.as_str() {
        "base64" => {
            let media_type = required_string(map, "media_type", path, ctx)?;
            let data = required_string(map, "data", path, ctx)?;
            ctx.unknown_fields(map, &["type", "media_type", "data"], path);
            ImageSource::Base64 { media_type, data }
        }
        "url" => {
            let url = required_string(map, "url", path, ctx)?;
            ctx.unknown_fields(map, &["type", "url"], path);
            ImageSource::Url(url)
        }
        "file" => {
            let file_id = required_string(map, "file_id", path, ctx)?;
            ctx.unknown_fields(map, &["type", "file_id"], path);
            ImageSource::FileId(file_id)
        }
        other => {
            return Err(ctx.invalid(
                path,
                format!("unknown Anthropic image source type `{other}`"),
            ));
        }
    };
    Ok(source)
}

fn decode_document_source(
    value: &Value,
    path: &str,
    ctx: &mut Ctx<'_>,
) -> Result<DocumentSource, Error> {
    let map = as_object(value, path, ctx)?;
    let kind = required_string(map, "type", path, ctx)?;
    let source = match kind.as_str() {
        "base64" => {
            let media_type = required_string(map, "media_type", path, ctx)?;
            let data = required_string(map, "data", path, ctx)?;
            ctx.unknown_fields(map, &["type", "media_type", "data"], path);
            DocumentSource::Base64 { media_type, data }
        }
        "text" => {
            let data = required_string(map, "data", path, ctx)?;
            let media_type = get_string(map, "media_type", path, ctx)?;
            if media_type
                .as_deref()
                .is_some_and(|value| value != "text/plain")
            {
                ctx.losses.dropped(
                    join_path(path, "media_type"),
                    "Anthropic plain-text documents only support text/plain",
                    map.get("media_type"),
                );
            }
            ctx.unknown_fields(map, &["type", "media_type", "data"], path);
            DocumentSource::PlainText { data }
        }
        "content" => {
            let content = map
                .get("content")
                .ok_or_else(|| ctx.invalid(path, "content document source is missing `content`"))?;
            let blocks = match content {
                Value::String(text) => vec![Block::Text(TextBlock {
                    text: text.clone(),
                    source_path: path.to_owned(),
                    ..Default::default()
                })],
                Value::Array(items) => {
                    let mut blocks = Vec::new();
                    for (index, item) in items.iter().enumerate() {
                        let block = decode_block(
                            item,
                            &join_path(&join_path(path, "content"), &index.to_string()),
                            ctx,
                        )?;
                        match &block {
                            Block::Text(_) | Block::Image(_) => blocks.push(block),
                            _ => ctx.losses.dropped(
                                join_path(&join_path(path, "content"), &index.to_string()),
                                "only text and image blocks are valid inside a content document source",
                                None,
                            ),
                        }
                    }
                    blocks
                }
                other => {
                    return Err(ctx.invalid(
                        &join_path(path, "content"),
                        format!(
                            "expected string or array, found {}",
                            crate::util::type_name(other)
                        ),
                    ));
                }
            };
            ctx.unknown_fields(map, &["type", "content"], path);
            DocumentSource::Content(blocks)
        }
        "url" => {
            let url = required_string(map, "url", path, ctx)?;
            ctx.unknown_fields(map, &["type", "url"], path);
            DocumentSource::Url(url)
        }
        "file" => {
            let file_id = required_string(map, "file_id", path, ctx)?;
            ctx.unknown_fields(map, &["type", "file_id"], path);
            DocumentSource::FileId(file_id)
        }
        other => {
            return Err(ctx.invalid(
                path,
                format!("unknown Anthropic document source type `{other}`"),
            ));
        }
    };
    Ok(source)
}

fn decode_tool_result_content(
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
    let items = as_array(value, path, ctx)?;
    let mut blocks = Vec::new();
    for (index, item) in items.iter().enumerate() {
        blocks.push(decode_block(
            item,
            &join_path(path, &index.to_string()),
            ctx,
        )?);
    }
    Ok(blocks)
}

pub(crate) fn encode_text_block(block: &TextBlock, path: &str, ctx: &mut Ctx<'_>) -> Value {
    let mut map = Map::new();
    map.insert("type".into(), Value::String("text".into()));
    map.insert("text".into(), Value::String(block.text.clone()));
    if !block.logprobs.is_empty() {
        ctx.losses.dropped(
            join_path(path, "logprobs"),
            "Anthropic Messages has no logprobs",
            Some(&Value::Array(block.logprobs.clone())),
        );
    }
    if !block.citations.is_empty() {
        map.insert("citations".into(), Value::Array(block.citations.clone()));
    }
    if !block.annotations.is_empty() {
        let annotations_path = if block.annotations_path.is_empty() {
            join_path(path, "annotations")
        } else {
            block.annotations_path.clone()
        };
        ctx.losses.dropped(
            annotations_path,
            "Anthropic Messages has no URL citation annotations",
            Some(&Value::Array(block.annotations.clone())),
        );
    }
    if let Some(cache) = &block.cache_control {
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_source_path(ctx, path), ctx),
        );
    }
    Value::Object(map)
}

pub(crate) fn encode_block(
    block: &Block,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    let path = block.source_path_or(path);
    match block {
        Block::Text(text) => encode_text_content(text, path, context, ctx),
        Block::Image(image) => encode_image_block(image, path, context, ctx),
        Block::Document(document) => encode_document_block(document, path, context, ctx),
        Block::Audio(_) => {
            ctx.losses.dropped(
                join_path(
                    path,
                    crate::util::source_field(ctx.from, "audio", "input_audio", "input_audio"),
                ),
                "Anthropic Messages has no audio content block",
                None,
            );
            None
        }
        Block::ToolUse(tool) => encode_tool_use_block(tool, path, context, ctx),
        Block::ToolResult(result) => encode_tool_result_block(result, path, context, ctx),
        Block::Thinking(thinking) => encode_thinking_block(thinking, path, context, ctx),
        Block::RedactedThinking(redacted) => {
            if !context.assistant() {
                ctx.losses.dropped(
                    path,
                    "redacted_thinking blocks are only valid in assistant messages",
                    None,
                );
                return None;
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("redacted_thinking".into()));
            map.insert("data".into(), Value::String(redacted.data.clone()));
            Some(Value::Object(map))
        }
        Block::Refusal(refusal) => {
            if !context.assistant() {
                ctx.losses.dropped(
                    path,
                    "refusal blocks are only valid in assistant messages",
                    None,
                );
                return None;
            }
            if refusal.text.is_empty() {
                ctx.losses.invalid(
                    path,
                    "empty text blocks are not valid Anthropic request content; the refusal block was dropped",
                    None,
                );
                return None;
            }
            ctx.losses.approximated(
                path,
                "OpenAI refusal content mapped to an Anthropic text block",
                None,
            );
            let mut map = Map::new();
            map.insert("type".into(), Value::String("text".into()));
            map.insert("text".into(), Value::String(refusal.text.clone()));
            Some(Value::Object(map))
        }
        Block::Opaque(opaque) => {
            ctx.losses.dropped(
                path,
                format!(
                    "Anthropic `{}` block has no representation in the target",
                    opaque.block_type
                ),
                Some(&opaque.value),
            );
            None
        }
    }
}

fn encode_text_content(
    text: &TextBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if text.text.is_empty() && context != BlockContext::ResponseAssistant {
        // Anthropic request TextBlockParams require a non-empty `text`.
        ctx.losses.invalid(
            path,
            "empty text blocks are not valid Anthropic request content; the block was dropped",
            None,
        );
        return None;
    }
    Some(encode_text_block(text, path, ctx))
}

fn encode_image_block(
    image: &ImageBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if !matches!(context, BlockContext::RequestUser) {
        ctx.losses.dropped(
            path,
            "image blocks are only valid in Anthropic user messages",
            None,
        );
        return None;
    }
    let source = match &image.source {
        ImageSource::Base64 { media_type, data } => {
            if !is_image_media_type(media_type) {
                ctx.losses.invalid(
                    join_path(path, "source/media_type"),
                    format!("unsupported Anthropic image media type `{media_type}`"),
                    None,
                );
                return None;
            }
            let mut source = Map::new();
            source.insert("type".into(), Value::String("base64".into()));
            source.insert("media_type".into(), Value::String(media_type.clone()));
            source.insert("data".into(), Value::String(data.clone()));
            Value::Object(source)
        }
        ImageSource::Url(url) => {
            let mut source = Map::new();
            source.insert("type".into(), Value::String("url".into()));
            source.insert("url".into(), Value::String(url.clone()));
            Value::Object(source)
        }
        ImageSource::FileId(file_id) => {
            if crate::convert::capabilities::file_id_namespace_changes(ctx.from, ctx.to) {
                ctx.losses.approximated(
                    path,
                    "file_id is provider-scoped; the reference may not resolve on the target provider",
                    Some(&Value::String(file_id.clone())),
                );
            }
            let mut source = Map::new();
            source.insert("type".into(), Value::String("file".into()));
            source.insert("file_id".into(), Value::String(file_id.clone()));
            Value::Object(source)
        }
    };
    let mut map = Map::new();
    map.insert("type".into(), Value::String("image".into()));
    map.insert("source".into(), source);
    if let Some(detail) = &image.detail {
        let detail_path = if ctx.from == crate::Format::OpenAiChatCompletions {
            join_path(path, "image_url/detail")
        } else {
            join_path(path, "detail")
        };
        ctx.losses.dropped(
            detail_path,
            "Anthropic images have no `detail` level",
            Some(&Value::String(detail.clone())),
        );
    }
    if let Some(transformations) = &image.transformations {
        map.insert("transformations".into(), transformations.clone());
    }
    if let Some(cache) = &image.cache_control {
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_source_path(ctx, path), ctx),
        );
    }
    Some(Value::Object(map))
}

fn encode_document_block(
    document: &DocumentBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if !matches!(context, BlockContext::RequestUser) {
        ctx.losses.dropped(
            path,
            "document blocks are only valid in Anthropic user messages",
            None,
        );
        return None;
    }
    if let DocumentSource::Url(url) = &document.source {
        let pdf = crate::convert::capabilities::is_pdf_url(url)
            || document
                .title
                .as_deref()
                .is_some_and(crate::convert::capabilities::is_pdf_filename);
        if !pdf {
            ctx.losses.dropped(
                join_path(
                    path,
                    crate::convert::capabilities::document_url_field(ctx.from),
                ),
                "Anthropic URL document sources only support PDF; the non-PDF document was dropped",
                Some(&Value::String(url.clone())),
            );
            return None;
        }
    }
    if let DocumentSource::FileId(file_id) = &document.source {
        match document.title.as_deref() {
            Some(title) if !crate::convert::capabilities::is_pdf_filename(title) => {
                let media_type = crate::convert::infer_media_type_hint(Some(title), false);
                let text = media_type
                    .as_deref()
                    .is_some_and(crate::convert::capabilities::is_text_media_type);
                if !text {
                    ctx.losses.dropped(
                        path,
                        "Anthropic document blocks support only PDF and plain-text files; the binary file reference was dropped",
                        Some(&Value::String(file_id.clone())),
                    );
                    return None;
                }
            }
            None => ctx.losses.approximated(
                path,
                "the file reference has no filename; its type cannot be verified against Anthropic's PDF/plain-text document support",
                None,
            ),
            Some(_) => {}
        }
    }
    let source = encode_document_source(&document.source, path, ctx)?;
    let mut map = Map::new();
    map.insert("type".into(), Value::String("document".into()));
    map.insert("source".into(), source);
    if let Some(title) = &document.title {
        let title_path = join_path(
            path,
            crate::util::source_field(ctx.from, "title", "file/filename", "filename"),
        );
        if title.is_empty() {
            ctx.losses.invalid(
                &title_path,
                "Anthropic document titles must not be empty; the title was dropped",
                Some(&Value::String(title.clone())),
            );
        } else if title.chars().count() > 500 {
            ctx.losses.approximated(
                &title_path,
                "Anthropic document titles are limited to 500 characters; the title was truncated",
                Some(&Value::String(title.clone())),
            );
            map.insert(
                "title".into(),
                Value::String(title.chars().take(500).collect()),
            );
        } else {
            map.insert("title".into(), Value::String(title.clone()));
        }
    }
    if let Some(document_context) = &document.context {
        map.insert("context".into(), Value::String(document_context.clone()));
    }
    if let Some(enabled) = document.citations_enabled {
        let mut citations = Map::new();
        citations.insert("enabled".into(), Value::Bool(enabled));
        map.insert("citations".into(), Value::Object(citations));
    }
    if let Some(cache) = &document.cache_control {
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_source_path(ctx, path), ctx),
        );
    }
    Some(Value::Object(map))
}

fn encode_tool_use_block(
    tool: &ToolUseBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if !context.assistant() {
        ctx.losses.dropped(
            path,
            "tool_use blocks are only valid in assistant messages",
            None,
        );
        return None;
    }
    let id = match crate::util::sanitized_anthropic_tool_id(&tool.id) {
        Some(sanitized) => {
            ctx.losses.invalid(
                crate::util::tool_call_id_source_path(ctx.from, path),
                "tool id does not match the Anthropic `^[a-zA-Z0-9_-]+$` pattern; a deterministic sanitized id was synthesized",
                Some(&Value::String(tool.id.clone())),
            );
            sanitized
        }
        None => tool.id.clone(),
    };
    if tool.custom_input.is_some() {
        ctx.losses.approximated(
            path,
            "custom tool call mapped to an Anthropic tool_use with the raw input wrapped in an `input` object",
            Some(&tool.input),
        );
    } else if let Some(raw) = &tool.raw_arguments {
        let canonical = serde_json::to_string(&tool.input).unwrap_or_default();
        if &canonical != raw {
            ctx.losses.approximated(
                crate::util::tool_arguments_source_path(ctx.from, path, false),
                "tool arguments were parsed and re-serialized for Anthropic; number precision, duplicate keys or formatting may have changed",
                Some(&Value::String(raw.clone())),
            );
        }
    }
    let mut map = Map::new();
    map.insert("type".into(), Value::String("tool_use".into()));
    map.insert("id".into(), Value::String(id));
    map.insert(
        "name".into(),
        Value::String(crate::util::sanitize_anthropic_name(
            &tool.name,
            128,
            &crate::util::tool_name_source_path(ctx.from, path, tool.custom_input.is_some()),
            ctx,
        )),
    );
    map.insert("input".into(), tool.input.clone());
    if let Some(cache) = &tool.cache_control {
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_source_path(ctx, path), ctx),
        );
    }
    if let Some(caller) = &tool.caller {
        map.insert("caller".into(), caller.clone());
    }
    if let Some(toolset_name) = &tool.toolset_name {
        map.insert("toolset_name".into(), Value::String(toolset_name.clone()));
    }
    Some(Value::Object(map))
}

fn encode_tool_result_block(
    result: &ToolResultBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if !matches!(context, BlockContext::RequestUser) {
        ctx.losses.dropped(
            path,
            "tool_result blocks are only valid in Anthropic user messages",
            None,
        );
        return None;
    }
    if ctx.dropped_tool_ids.contains(&result.tool_use_id) {
        ctx.losses.dropped(
            path,
            "tool_result refers to a tool call that was dropped; an Anthropic tool_result requires a preceding tool_use",
            Some(&Value::String(result.tool_use_id.clone())),
        );
        return None;
    }
    let tool_use_id = match crate::util::sanitized_anthropic_tool_id(&result.tool_use_id) {
        Some(sanitized) => {
            ctx.losses.invalid(
                join_path(
                    path,
                    crate::util::source_field(ctx.from, "tool_use_id", "tool_call_id", "call_id"),
                ),
                "tool_use_id does not match the Anthropic `^[a-zA-Z0-9_-]+$` pattern; a deterministic sanitized id was synthesized",
                Some(&Value::String(result.tool_use_id.clone())),
            );
            sanitized
        }
        None => result.tool_use_id.clone(),
    };
    let mut map = Map::new();
    map.insert("type".into(), Value::String("tool_result".into()));
    map.insert("tool_use_id".into(), Value::String(tool_use_id));
    if !result.content.is_empty() {
        map.insert(
            "content".into(),
            encode_tool_result_content(&result.content, &join_path(path, "content"), ctx),
        );
    }
    if let Some(is_error) = result.is_error {
        map.insert("is_error".into(), Value::Bool(is_error));
    }
    if let Some(cache) = &result.cache_control {
        map.insert(
            "cache_control".into(),
            encode_cache_control(cache, &cache_source_path(ctx, path), ctx),
        );
    }
    if let Some(toolset_name) = &result.toolset_name {
        map.insert("toolset_name".into(), Value::String(toolset_name.clone()));
    }
    Some(Value::Object(map))
}

fn encode_thinking_block(
    thinking: &ThinkingBlock,
    path: &str,
    context: BlockContext,
    ctx: &mut Ctx<'_>,
) -> Option<Value> {
    if !context.assistant() {
        ctx.losses.dropped(
            path,
            "thinking blocks are only valid in assistant messages",
            None,
        );
        return None;
    }
    let signature = match &thinking.signature {
        Some(signature) => {
            if ctx.from != crate::Format::AnthropicMessages {
                ctx.losses.approximated(
                    join_path(
                        path,
                        crate::util::source_field(
                            ctx.from,
                            "signature",
                            "reasoning_content/signature",
                            "encrypted_content",
                        ),
                    ),
                    "provider-scoped reasoning signatures are copied as Anthropic thinking signatures; the target provider may reject them",
                    Some(&Value::String(signature.clone())),
                );
            }
            signature.clone()
        }
        None => {
            if context == BlockContext::RequestAssistant {
                if ctx.options.reasoning_replay == crate::ReasoningReplay::UnsignedThinking {
                    ctx.losses.synthesized(
                        path,
                        "OpenAI reasoning has no Anthropic thinking signature; the block was replayed with an empty signature",
                        None,
                    );
                    String::new()
                } else {
                    ctx.losses.dropped(
                        path,
                        "OpenAI reasoning has no Anthropic thinking signature, so the block cannot be replayed in a request",
                        None,
                    );
                    return None;
                }
            } else {
                ctx.losses.synthesized(
                    path,
                    "thinking block from OpenAI reasoning has no signature; an empty string was emitted",
                    None,
                );
                String::new()
            }
        }
    };
    if thinking.text.is_empty() && thinking.signature.is_some() {
        ctx.losses.approximated(
            path,
            "an encrypted-only reasoning item was emitted as an Anthropic thinking block; the original thinking/redacted_thinking distinction cannot be recovered",
            None,
        );
    }
    let mut map = Map::new();
    map.insert("type".into(), Value::String("thinking".into()));
    map.insert("thinking".into(), Value::String(thinking.text.clone()));
    map.insert("signature".into(), Value::String(signature));
    Some(Value::Object(map))
}

fn encode_document_source(source: &DocumentSource, path: &str, ctx: &mut Ctx<'_>) -> Option<Value> {
    match source {
        DocumentSource::Base64 { media_type, data } => {
            if media_type != "application/pdf" {
                ctx.losses.invalid(
                    join_path(
                        path,
                        crate::convert::capabilities::document_media_type_field(ctx.from),
                    ),
                    format!("Anthropic base64 documents only support application/pdf, found `{media_type}`"),
                    None,
                );
                return None;
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("base64".into()));
            map.insert("media_type".into(), Value::String(media_type.clone()));
            map.insert("data".into(), Value::String(data.clone()));
            Some(Value::Object(map))
        }
        DocumentSource::PlainText { data } => {
            let mut map = Map::new();
            map.insert("type".into(), Value::String("text".into()));
            map.insert("media_type".into(), Value::String("text/plain".into()));
            map.insert("data".into(), Value::String(data.clone()));
            Some(Value::Object(map))
        }
        DocumentSource::Url(url) => {
            let mut map = Map::new();
            map.insert("type".into(), Value::String("url".into()));
            map.insert("url".into(), Value::String(url.clone()));
            Some(Value::Object(map))
        }
        DocumentSource::FileId(file_id) => {
            if crate::convert::capabilities::file_id_namespace_changes(ctx.from, ctx.to) {
                ctx.losses.approximated(
                    path,
                    "file_id is provider-scoped; the reference may not resolve on the target provider",
                    Some(&Value::String(file_id.clone())),
                );
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("file".into()));
            map.insert("file_id".into(), Value::String(file_id.clone()));
            Some(Value::Object(map))
        }
        DocumentSource::Content(blocks) => {
            let mut content = Vec::new();
            for (index, block) in blocks.iter().enumerate() {
                if let Some(value) = encode_block(
                    block,
                    &join_path(&join_path(path, "source/content"), &index.to_string()),
                    BlockContext::RequestUser,
                    ctx,
                ) {
                    content.push(value);
                }
            }
            let mut map = Map::new();
            map.insert("type".into(), Value::String("content".into()));
            map.insert("content".into(), Value::Array(content));
            Some(Value::Object(map))
        }
    }
}

pub(crate) fn encode_tool_result_content(blocks: &[Block], path: &str, ctx: &mut Ctx<'_>) -> Value {
    if blocks.len() == 1
        && let Block::Text(text) = &blocks[0]
        && text.cache_control.is_none()
        && text.citations.is_empty()
    {
        return Value::String(text.text.clone());
    }
    let mut content = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if let Some(value) = encode_block(
            block,
            &join_path(path, &index.to_string()),
            BlockContext::RequestUser,
            ctx,
        ) {
            content.push(value);
        }
    }
    if content.is_empty() {
        Value::String(String::new())
    } else {
        Value::Array(content)
    }
}
