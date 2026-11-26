//! Lossless-as-possible conversion between LLM wire protocols.
//!
//! Nazgul converts request bodies, non-streaming response bodies, SSE streams and
//! error bodies between supported endpoint formats. The currently implemented
//! formats are OpenAI Chat Completions, the OpenAI Responses API and Anthropic
//! Messages. The core is a protocol-neutral IR plus one codec module per format,
//! so further endpoints can be added without changing the façade.
//!
//! Every conversion returns a list of [`Loss`] values describing information that
//! the target format cannot represent exactly. In [`ConversionOptions::strict`]
//! mode any loss turns the conversion into an [`Error::Lossy`] error instead of
//! returning a best-effort body.
//!
//! # Example
//!
//! ```
//! use nazgul::{Direction, Format, convert};
//!
//! let openai_request = r#"{
//!     "model": "gpt-5.5",
//!     "messages": [{"role": "user", "content": "Hello"}]
//! }"#;
//! let result = convert(
//!     Direction::Input,
//!     Format::OpenAiChatCompletions,
//!     Format::AnthropicMessages,
//!     openai_request,
//! )
//! .unwrap();
//! assert!(result.body.contains("\"max_tokens\""));
//! assert!(result.losses.iter().any(|loss| loss.kind == nazgul::LossKind::Synthesized));
//! ```

#![forbid(unsafe_code)]

mod convert;
mod error;
mod ir;
mod loss;
mod sse;
mod util;

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub use error::Error;
pub use loss::{Loss, LossKind};

use util::Ctx;

/// Direction of the payload being converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// A request body (client → model).
    Input,
    /// A response body or SSE stream (model → client).
    Output,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Direction::Input => f.write_str("input"),
            Direction::Output => f.write_str("output"),
        }
    }
}

/// A supported wire protocol endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// OpenAI `POST /chat/completions`, including streaming chunks and `[DONE]`.
    OpenAiChatCompletions,
    /// OpenAI `POST /responses`, including streaming events.
    OpenAiResponses,
    /// Anthropic `POST /messages`, including streaming events.
    AnthropicMessages,
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Format::OpenAiChatCompletions => f.write_str("OpenAI Chat Completions"),
            Format::OpenAiResponses => f.write_str("OpenAI Responses"),
            Format::AnthropicMessages => f.write_str("Anthropic Messages"),
        }
    }
}

/// Policy for synthesizing the OpenAI `created` timestamp when the source has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampPolicy {
    /// Use a fixed Unix timestamp. The default is `0`, which keeps conversions deterministic.
    Fixed(i64),
    /// Use the current system time.
    Now,
}

impl Default for TimestampPolicy {
    fn default() -> Self {
        Self::Fixed(0)
    }
}

/// How Anthropic thinking blocks map to OpenAI reasoning fields.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum ThinkingField {
    /// Use the DeepSeek-style non-standard `reasoning_content` field. Because
    /// the field is not part of the OpenAI schema, using it reports an
    /// [`LossKind::Approximated`] loss.
    #[default]
    ReasoningContent,
    /// Use the non-standard `reasoning` field. Because the field is not part
    /// of the OpenAI schema, using it reports an [`LossKind::Approximated`]
    /// loss.
    Reasoning,
    /// Use a caller-provided field name. Names that collide with standard OpenAI
    /// message fields (for example `content` or `tool_calls`) are treated like
    /// [`ThinkingField::Drop`] so the output stays valid. Using a custom field
    /// reports an [`LossKind::Approximated`] loss because it is not part of the
    /// OpenAI schema.
    Custom(String),
    /// Do not use an OpenAI extension field; thinking/reasoning content is dropped.
    Drop,
}

/// OpenAI field used to carry the token limit when converting Anthropic requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MaxTokensField {
    /// The current OpenAI field (`max_completion_tokens`). Deprecated
    /// `max_tokens` requests are still understood when decoding.
    #[default]
    MaxCompletionTokens,
    /// The legacy `max_tokens` field, which most OpenAI-compatible providers
    /// (including DeepSeek) still honor exclusively.
    MaxTokens,
}

/// How OpenAI reasoning content without a signature is replayed into Anthropic
/// requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ReasoningReplay {
    /// Drop the reasoning content and report the loss. Anthropic requires a
    /// signature for thinking blocks, so this is the safe default.
    #[default]
    Drop,
    /// Emit an Anthropic `thinking` block with an empty signature and report the
    /// synthesized signature. Providers that do not validate signatures (for
    /// example DeepSeek's Anthropic-compatible endpoint) use it to restore the
    /// reasoning context; the real Anthropic API rejects it.
    UnsignedThinking,
}

/// Whether converted OpenAI stream chunks carry token usage, mirroring the
/// client request's `stream_options.include_usage` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StreamUsage {
    /// Emit a `usage` field (null on every regular chunk) and a dedicated final
    /// chunk with empty `choices`, matching a client that requested
    /// `stream_options.include_usage: true`.
    Include,
    /// Omit usage from the OpenAI stream entirely, matching OpenAI's default
    /// when the client did not request `stream_options.include_usage`. Source
    /// usage is intentionally not reported as a loss: the target stream carries
    /// no usage for such clients.
    #[default]
    Omit,
}

/// Options controlling a conversion.
#[derive(Clone, Debug)]
pub struct ConversionOptions {
    /// `max_tokens` to use when converting an OpenAI request that omits both
    /// `max_completion_tokens` and `max_tokens`, because Anthropic requires it.
    pub default_max_tokens: u32,
    /// How to synthesize the OpenAI `created` field from an Anthropic response.
    pub timestamp: TimestampPolicy,
    /// OpenAI reasoning field used for Anthropic thinking content.
    pub thinking: ThinkingField,
    /// OpenAI request field that carries the Anthropic token limit.
    pub max_tokens_field: MaxTokensField,
    /// How OpenAI reasoning content is replayed into Anthropic requests.
    pub reasoning_replay: ReasoningReplay,
    /// Whether converted OpenAI streams carry token usage. Set this to
    /// [`StreamUsage::Include`] when the original OpenAI Chat Completions
    /// request had `stream_options.include_usage: true`. Only affects streams
    /// that target OpenAI Chat Completions.
    pub stream_usage: StreamUsage,
    /// Reject any conversion that produces at least one [`Loss`].
    pub strict: bool,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            default_max_tokens: 32_000,
            timestamp: TimestampPolicy::Fixed(0),
            thinking: ThinkingField::ReasoningContent,
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            reasoning_replay: ReasoningReplay::Drop,
            stream_usage: StreamUsage::Omit,
            strict: false,
        }
    }
}

impl ConversionOptions {
    pub(crate) fn timestamp_now(&self) -> i64 {
        match self.timestamp {
            TimestampPolicy::Fixed(value) => value,
            TimestampPolicy::Now => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs() as i64)
                .unwrap_or(0),
        }
    }
}

/// Result of a successful conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct ConversionOutput {
    /// Converted JSON body or canonical SSE frames.
    pub body: String,
    /// Information that had to be dropped, approximated, synthesized or reordered.
    pub losses: Vec<Loss>,
    /// Whether the body is an SSE stream.
    pub is_stream: bool,
}

/// Convert a whole payload with default options.
pub fn convert(
    direction: Direction,
    from: Format,
    to: Format,
    body: &str,
) -> Result<ConversionOutput, Error> {
    convert_with_options(direction, from, to, body, &ConversionOptions::default())
}

/// Convert a whole payload.
///
/// When `from` and `to` are identical the body is passed through verbatim: it
/// is not parsed, no bytes are rewritten and no losses are reported. Otherwise
/// the body is converted; for [`Direction::Output`] it is auto-detected as JSON
/// when (after leading whitespace) it starts with `{` or `[`, and as SSE
/// otherwise, while for [`Direction::Input`] it must be JSON.
pub fn convert_with_options(
    direction: Direction,
    from: Format,
    to: Format,
    body: &str,
    options: &ConversionOptions,
) -> Result<ConversionOutput, Error> {
    if body.trim().is_empty() {
        return Err(Error::InvalidBody {
            direction,
            format: from,
            message: "empty body".into(),
        });
    }

    let is_stream = direction == Direction::Output && !looks_like_json(body);

    if from == to {
        return Ok(ConversionOutput {
            body: body.to_owned(),
            losses: Vec::new(),
            is_stream,
        });
    }

    if direction == Direction::Input {
        let value = parse_json(from, direction, body)?;
        if let Some((output, losses)) = convert_error_payload(direction, from, to, &value, options)?
        {
            let mut ctx = Ctx::new(direction, from, to, options);
            ctx.losses.merge(losses);
            return finish_json(output, direction, from, ctx, options);
        }
        let mut ctx = Ctx::new(direction, from, to, options);
        let request = convert::decode_request(from, &value, &mut ctx)?;
        let output = convert::encode_request(to, &request, &mut ctx)?;
        return finish_json(output, direction, from, ctx, options);
    }

    if is_stream {
        let mut converter = StreamConverter::new(direction, from, to, options.clone())?;
        let mut output = converter.push(body.as_bytes())?;
        output.push_str(&converter.finish()?);
        return Ok(ConversionOutput {
            body: output,
            losses: converter.take_losses(),
            is_stream: true,
        });
    }

    let value = parse_json(from, direction, body)?;
    if let Some((output, losses)) = convert_error_payload(direction, from, to, &value, options)? {
        let mut ctx = Ctx::new(direction, from, to, options);
        ctx.losses.merge(losses);
        return finish_json(output, direction, from, ctx, options);
    }
    let mut ctx = Ctx::new(direction, from, to, options);
    let response = convert::decode_response(from, &value, &mut ctx)?;
    let output = convert::encode_response(to, &response, &mut ctx)?;
    finish_json(output, direction, from, ctx, options)
}

/// Incremental SSE converter.
///
/// Feed arbitrary network chunks to [`push`](Self::push) and forward the returned
/// SSE frames to the client. Call [`finish`](Self::finish) at end of stream.
pub struct StreamConverter {
    direction: Direction,
    from: Format,
    to: Format,
    options: ConversionOptions,
    decoder: sse::SseDecoder,
    transcoder: Box<dyn convert::SseTranscoder>,
    finished: bool,
}

impl fmt::Debug for StreamConverter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamConverter")
            .field("direction", &self.direction)
            .field("from", &self.from)
            .field("to", &self.to)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl StreamConverter {
    /// Create a streaming converter.
    ///
    /// Only response streams are supported, so `direction` must be
    /// [`Direction::Output`] and the source and target formats must differ.
    /// Identity streams (same source and target format) are rejected because
    /// decoding and re-encoding would re-frame the SSE bytes; forward the raw
    /// stream unchanged instead.
    pub fn new(
        direction: Direction,
        from: Format,
        to: Format,
        options: ConversionOptions,
    ) -> Result<Self, Error> {
        if direction != Direction::Output {
            return Err(Error::Unsupported {
                direction,
                from,
                to,
                reason: "only response bodies can be streamed".into(),
            });
        }
        if from == to {
            return Err(Error::Unsupported {
                direction,
                from,
                to,
                reason: "identity streams are passed through by the caller".into(),
            });
        }
        let transcoder = convert::new_stream_transcoder(from, to);
        Ok(Self {
            direction,
            from,
            to,
            options,
            decoder: sse::SseDecoder::new(),
            transcoder,
            finished: false,
        })
    }

    /// Feed a chunk of source bytes. Returns complete target SSE frames.
    pub fn push(&mut self, chunk: &[u8]) -> Result<String, Error> {
        if self.finished {
            return Err(Error::InvalidSse("push() called after finish()".into()));
        }
        let events = self.decoder.push(chunk)?;
        let mut output = String::new();
        for event in events {
            output.push_str(&self.transcoder.push(&event, &self.options)?);
        }
        self.check_strict()?;
        Ok(output)
    }

    /// Flush the final source event and emit target stream terminators.
    pub fn finish(&mut self) -> Result<String, Error> {
        if self.finished {
            return Ok(String::new());
        }
        let mut output = String::new();
        for event in self.decoder.finish()? {
            output.push_str(&self.transcoder.push(&event, &self.options)?);
        }
        output.push_str(&self.transcoder.finish(&self.options)?);
        self.finished = true;
        self.check_strict()?;
        Ok(output)
    }

    /// Losses accumulated so far.
    pub fn losses(&self) -> &[Loss] {
        self.transcoder.losses()
    }

    /// Take the accumulated losses.
    pub fn take_losses(&mut self) -> Vec<Loss> {
        self.transcoder.take_losses()
    }

    fn check_strict(&mut self) -> Result<(), Error> {
        if self.options.strict && !self.transcoder.losses().is_empty() {
            return Err(Error::Lossy {
                losses: self.transcoder.take_losses(),
            });
        }
        Ok(())
    }
}

fn parse_json(
    format: Format,
    direction: Direction,
    body: &str,
) -> Result<serde_json::Value, Error> {
    serde_json::from_str(body).map_err(|source| Error::Json {
        direction,
        format,
        source,
    })
}

/// Convert an error body, trying each plausible dialect until one decodes.
///
/// The source dialect is preferred, then the target dialect (a payload already
/// valid for the target can be re-encoded in place), then the remaining known
/// dialects. A decode failure never stops the fallback chain.
fn convert_error_payload(
    direction: Direction,
    from: Format,
    to: Format,
    value: &serde_json::Value,
    options: &ConversionOptions,
) -> Result<Option<(serde_json::Value, Vec<Loss>)>, Error> {
    let dialects = [from, to, Format::AnthropicMessages, Format::OpenAiResponses];
    let mut first_error = None;
    for (index, dialect) in dialects.iter().enumerate() {
        if dialects[..index].contains(dialect) || !convert::is_error_body(*dialect, value) {
            continue;
        }
        let mut ctx = Ctx::new(direction, from, to, options);
        match convert::decode_error(*dialect, value, &mut ctx) {
            Ok(error) => {
                let output = convert::encode_error(to, &error, &mut ctx)?;
                let mut losses = ctx.losses.take();
                if *dialect == Format::OpenAiResponses && responses_error_type_is_implicit(value) {
                    // The type came from `code`; point type-mapping losses at
                    // the field the source actually carried.
                    for loss in &mut losses {
                        if loss.path == "/error/type" {
                            loss.path = "/error/code".into();
                        }
                    }
                }
                return Ok(Some((output, losses)));
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if first_error.is_none()
        && let Some(error) = flat_provider_error(value)
    {
        let mut ctx = Ctx::new(direction, from, to, options);
        if let Some(map) = value.as_object() {
            for (key, value) in map {
                if !matches!(key.as_str(), "code" | "message" | "request_id") {
                    ctx.losses.dropped(
                        format!("/{key}"),
                        format!("flat provider error field `{key}` has no target representation"),
                        Some(value),
                    );
                }
            }
        }
        let output = convert::encode_error(to, &error, &mut ctx)?;
        let mut losses = ctx.losses.take();
        for loss in &mut losses {
            if loss.path == "/error/type" || loss.path == "/error/code" {
                loss.path = "/code".into();
            } else if let Some(rest) = loss.path.strip_prefix("/error/") {
                loss.path = format!("/{rest}");
            }
        }
        return Ok(Some((output, losses)));
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

/// Whether a Responses error object omitted `type` but carried `code`.
fn responses_error_type_is_implicit(value: &serde_json::Value) -> bool {
    let Some(error) = value.get("error").and_then(serde_json::Value::as_object) else {
        return false;
    };
    !error
        .get("type")
        .is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
        && error
            .get("code")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|code| !code.is_empty())
}

/// Some OpenAI-compatible providers return a flat `{code, message}` error
/// object even on their Anthropic endpoint. Accept that shape only when no
/// documented envelope is present, so real protocol errors keep precedence.
fn flat_provider_error(value: &serde_json::Value) -> Option<ir::ErrorBody> {
    let map = value.as_object()?;
    if map.contains_key("error")
        || map.contains_key("object")
        || map.contains_key("choices")
        || map.contains_key("output")
        || map.contains_key("model")
        || map.get("type").is_some_and(|value| !value.is_null())
    {
        return None;
    }
    let message = map.get("message")?.as_str()?.to_owned();
    if message.is_empty() {
        return None;
    }
    let code = map
        .get("code")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let request_id = map
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if code.is_none() && request_id.is_none() {
        return None;
    }
    Some(ir::ErrorBody {
        kind: code.clone().unwrap_or_else(|| "api_error".into()),
        message,
        code,
        param: None,
        request_id,
        misalignment: None,
        dialect: ir::ErrorDialect::OpenAi,
    })
}

fn finish_json(
    value: serde_json::Value,
    direction: Direction,
    format: Format,
    mut ctx: Ctx<'_>,
    options: &ConversionOptions,
) -> Result<ConversionOutput, Error> {
    let losses = ctx.losses.take();
    if options.strict && !losses.is_empty() {
        return Err(Error::Lossy { losses });
    }
    let body = serde_json::to_string(&value).map_err(|source| Error::Json {
        direction,
        format,
        source,
    })?;
    Ok(ConversionOutput {
        body,
        losses,
        is_stream: false,
    })
}

fn looks_like_json(body: &str) -> bool {
    let trimmed = body.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}
