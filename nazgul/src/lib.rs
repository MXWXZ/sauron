//! Lossless-as-possible conversion between LLM wire protocols.
//!
//! Nazgul converts request bodies, response bodies, SSE streams and error
//! bodies between OpenAI Chat Completions, OpenAI Responses and Anthropic
//! Messages. It uses a protocol-neutral IR with one codec per format, and
//! reports every unavoidable information loss as a [`Loss`]. Strict mode turns
//! any loss into an [`Error::Lossy`] error instead of returning a best-effort
//! body.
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
    /// Use the DeepSeek-style non-standard `reasoning_content` field; using it
    /// reports an [`LossKind::Approximated`] loss.
    #[default]
    ReasoningContent,
    /// Use the non-standard `reasoning` field; using it reports an
    /// [`LossKind::Approximated`] loss.
    Reasoning,
    /// Use a caller-provided field name; reserved OpenAI message field names
    /// are treated like [`ThinkingField::Drop`], and custom fields report an
    /// [`LossKind::Approximated`] loss.
    Custom(String),
    /// Drop thinking/reasoning content.
    Drop,
}

/// OpenAI field used to carry the token limit when converting Anthropic requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MaxTokensField {
    /// The current OpenAI field (`max_completion_tokens`); the deprecated
    /// `max_tokens` is still understood when decoding.
    #[default]
    MaxCompletionTokens,
    /// The legacy `max_tokens` field honored by most OpenAI-compatible providers.
    MaxTokens,
}

/// How OpenAI reasoning content without a signature is replayed into Anthropic
/// requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ReasoningReplay {
    /// Drop the reasoning content and report the loss; Anthropic requires a
    /// signature for thinking blocks.
    #[default]
    Drop,
    /// Emit a `thinking` block with an empty signature and report the
    /// synthesized signature. Providers that do not validate signatures use it
    /// to restore reasoning context; the real Anthropic API rejects it.
    UnsignedThinking,
}

/// Whether converted OpenAI stream chunks carry token usage, mirroring the
/// client request's `stream_options.include_usage` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StreamUsage {
    /// Emit a `usage` field (null on regular chunks) and a final usage-only
    /// chunk, matching `stream_options.include_usage: true`.
    Include,
    /// Omit usage from the OpenAI stream, matching OpenAI's default.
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
    /// Whether converted OpenAI streams carry token usage; set to
    /// [`StreamUsage::Include`] when the client requested it. Only affects
    /// streams targeting OpenAI Chat Completions.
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

/// Convert a whole payload. Identical formats pass through verbatim (no parse,
/// no losses). Output bodies are auto-detected as JSON or SSE; input bodies
/// must be JSON.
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

/// Incremental SSE converter: feed network chunks to [`push`](Self::push) and
/// call [`finish`](Self::finish) at end of stream.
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
    /// Create a streaming converter for a non-identity output conversion;
    /// identity streams must be forwarded unchanged.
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
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    serde_json::from_str(body).map_err(|source| Error::Json {
        direction,
        format,
        source,
    })
}

/// Convert an error body, trying the source, target and remaining dialects
/// until one decodes. A decode failure never stops the fallback chain.
fn convert_error_payload(
    direction: Direction,
    from: Format,
    to: Format,
    value: &serde_json::Value,
    options: &ConversionOptions,
) -> Result<Option<(serde_json::Value, Vec<Loss>)>, Error> {
    let Some((error, losses)) = decode_error_any(direction, from, to, value, options)? else {
        return Ok(None);
    };
    let mut ctx = Ctx::new(direction, from, to, options);
    ctx.losses.merge(losses);
    let output = convert::encode_error(to, &error, &mut ctx)?;
    Ok(Some((output, ctx.losses.take())))
}

/// Decode an error body from any supported dialect, including the flat
/// provider error and Responses stream event shapes. This is shared by the
/// buffered facade and the SSE transcoders so both apply the same fallback
/// chain and report the same source losses.
pub(crate) fn decode_error_any(
    direction: Direction,
    from: Format,
    to: Format,
    value: &serde_json::Value,
    options: &ConversionOptions,
) -> Result<Option<(ir::ErrorBody, Vec<Loss>)>, Error> {
    let dialects = [from, to, Format::AnthropicMessages, Format::OpenAiResponses];
    let mut first_error = None;
    for (index, dialect) in dialects.iter().enumerate() {
        if dialects[..index].contains(dialect) || !convert::is_error_body(*dialect, value) {
            continue;
        }
        let mut ctx = Ctx::new(direction, from, to, options);
        match convert::decode_error(*dialect, value, &mut ctx) {
            Ok(error) => {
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
                return Ok(Some((error, losses)));
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if first_error.is_none() {
        let mut ctx = Ctx::new(direction, from, to, options);
        if let Some(error) = flat_provider_error(value, &mut ctx) {
            if let Some(map) = value.as_object() {
                for (key, value) in map {
                    if !matches!(key.as_str(), "code" | "message" | "request_id") {
                        ctx.losses.dropped(
                            format!("/{key}"),
                            format!(
                                "flat provider error field `{key}` has no target representation"
                            ),
                            Some(value),
                        );
                    }
                }
            }
            let mut losses = ctx.losses.take();
            for loss in &mut losses {
                if loss.path == "/error/type" || loss.path == "/error/code" {
                    loss.path = "/code".into();
                } else if let Some(rest) = loss.path.strip_prefix("/error/") {
                    loss.path = format!("/{rest}");
                }
            }
            return Ok(Some((error, losses)));
        }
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
    error.get("type").is_none_or(serde_json::Value::is_null)
        && error
            .get("code")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|code| !code.is_empty())
}

/// Some OpenAI-compatible providers return a flat `{code, message}` error
/// object even on their Anthropic endpoint; accept it only when no documented
/// envelope is present.
fn flat_provider_error(value: &serde_json::Value, ctx: &mut Ctx<'_>) -> Option<ir::ErrorBody> {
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
    let code = match util::get_string_lossy(map, "code", "", ctx) {
        Ok(code) => code,
        Err(_) => {
            ctx.losses.invalid(
                "/code",
                "flat provider error `code` is not a scalar; it was dropped",
                map.get("code"),
            );
            None
        }
    };
    let request_id = match util::get_string_lossy(map, "request_id", "", ctx) {
        Ok(request_id) => request_id,
        Err(_) => {
            ctx.losses.invalid(
                "/request_id",
                "flat provider error `request_id` is not a scalar; it was dropped",
                map.get("request_id"),
            );
            None
        }
    };
    if code.is_none() && request_id.is_none() {
        return None;
    }
    let kind = match code.clone().filter(|code| !code.is_empty()) {
        Some(code) => {
            ctx.losses.approximated(
                "/code",
                "flat provider error has no `type`; its `code` was used as the error type",
                Some(&serde_json::Value::String(code.clone())),
            );
            code
        }
        None => {
            ctx.losses.synthesized(
                "/type",
                "flat provider error has neither `type` nor a usable `code`; `api_error` was synthesized",
                None,
            );
            "api_error".into()
        }
    };
    let type_source_path = if code.as_deref().is_some_and(|code| !code.is_empty()) {
        "/code"
    } else {
        "/type"
    };
    Some(ir::ErrorBody {
        kind,
        message,
        code,
        param: None,
        request_id,
        type_source_path: type_source_path.into(),
        code_source_path: "/code".into(),
        param_source_path: "/param".into(),
        misalignment_source_path: "/misalignment".into(),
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
    let trimmed = body.strip_prefix('\u{feff}').unwrap_or(body).trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}
