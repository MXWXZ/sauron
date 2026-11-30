//! Forwarding of gateway requests to upstream LLM providers.

use std::{
    collections::{HashMap, VecDeque},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use actix_cloud::{
    actix_web::{
        HttpResponse, HttpResponseBuilder,
        http::{
            StatusCode,
            header::{self, HeaderValue},
        },
        web::Bytes,
    },
    chrono::{DateTime, Utc},
    memorydb::MemoryDB,
    state::GlobalState,
    tokio::{self, sync::oneshot},
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use futures_util::{Stream, StreamExt as _, stream};
use nazgul::{ConversionOptions, Direction, Format, Loss, StreamConverter};
use sea_orm::{DatabaseConnection, prelude::Decimal};
use serde_json::Value;

use crate::{
    api::Sauron,
    core::{
        billing,
        conversion::{self, Conversion},
        entity::{
            billing::{Pricing, VirtualKeyQuota},
            upstream_llms::{self, Endpoint, Provider},
        },
        gateway::{
            error::{GatewayError, sse_error_event},
            logging::RequestLogContext,
            scheduler::SlotLease,
            session::{self, SessionRoute},
        },
        request_log::{CompletedLog, OutputtingLog, SentLog, service::RequestLogService},
        route_cache,
    },
};

/// A gateway request to forward to its upstream.
pub(super) struct ForwardRequest<'a> {
    pub upstream: &'a upstream_llms::Model,
    /// Model that replaces the client-requested one.
    pub model: &'a str,
    /// Parsed request body; the model is rewritten before sending.
    pub payload: Value,
    /// Request endpoint to upstream endpoint mapping for this attempt.
    pub conversion: Conversion,
    pub headers: &'a HashMap<String, String>,
    pub stream: bool,
    pub log: &'a RequestLogContext,
    /// Virtual key of the request, used to record usage.
    pub vkey_id: HyUuid,
    /// Quota configuration of the virtual key.
    pub vkey_quota: &'a VirtualKeyQuota,
    /// Time at which this attempt started.
    pub started_at: DateTime<Utc>,
    /// Session route to cache once a streaming response completes without
    /// error.
    pub session: Option<SessionCache>,
    /// Scheduler lease held by this attempt (a slot or an unlimited-upstream
    /// occupancy marker); released when the upstream output ends (buffered
    /// return, or the end/drop of a streaming body).
    pub lease: Option<SlotLease>,
}

/// A session route to cache after a successful streaming response.
pub(super) struct SessionCache {
    pub request_endpoint: Endpoint,
    pub vkid: HyUuid,
    pub session_id: String,
    pub route: SessionRoute,
    pub ttl: Duration,
}

/// Result of forwarding a request to an upstream.
pub(super) enum ForwardOutcome {
    /// The upstream returned a buffered success response.
    Success {
        response: HttpResponse,
        usage: MessageUsage,
    },
    /// The upstream returned a success response whose body is streamed to the
    /// client; the log is completed when the body ends.
    Streaming(HttpResponse),
    /// The upstream returned a non-success response; `error` carries its raw
    /// body.
    Failure {
        response: HttpResponse,
        error: String,
    },
}

/// Error of a failed forwarding attempt.
pub(super) struct ForwardError {
    pub error: GatewayError,
    /// Whether the upstream was contacted; uncounted failures (input
    /// conversion) must not touch the breaker or `last_error`.
    pub counted: bool,
}

impl ForwardError {
    /// Failure after the upstream was contacted; counted towards the breaker.
    fn counted(error: GatewayError) -> Self {
        Self {
            error,
            counted: true,
        }
    }

    /// Failure before the upstream was contacted.
    fn uncounted(error: GatewayError) -> Self {
        Self {
            error,
            counted: false,
        }
    }

    /// Transport failure while talking to the upstream.
    fn upstream(err: &dyn std::error::Error) -> Self {
        Self::counted(GatewayError::Upstream(error_chain(err)))
    }

    /// Protocol conversion failure before the upstream was contacted.
    fn conversion(err: impl std::fmt::Display) -> Self {
        Self::uncounted(GatewayError::InvalidRequest(format!(
            "protocol conversion failed: {err}"
        )))
    }

    /// Protocol conversion failure after the upstream responded.
    fn output_conversion(err: impl std::fmt::Display) -> Self {
        Self::counted(GatewayError::Upstream(format!(
            "protocol conversion failed: {err}"
        )))
    }
}

/// Token usage and stop reason of a provider response.
#[derive(Default)]
pub(super) struct MessageUsage {
    pub stop_reason: Option<String>,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    pub cached_tokens: Option<i32>,
}

/// Convert a JSON token count to the request-log integer type.
fn token_value(value: Option<&Value>) -> Option<i32> {
    value
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
}

/// Set `slot` when `value` carries a token count.
fn update_token(slot: &mut Option<i32>, value: Option<&Value>) {
    if let Some(value) = token_value(value) {
        *slot = Some(value);
    }
}

impl MessageUsage {
    /// Apply an Anthropic Messages `usage` object.
    fn apply_anthropic_usage(&mut self, usage: &Value) {
        update_token(&mut self.input_tokens, usage.get("input_tokens"));
        update_token(&mut self.output_tokens, usage.get("output_tokens"));
        update_token(
            &mut self.cached_tokens,
            usage.get("cache_read_input_tokens"),
        );
    }

    /// Apply an OpenAI Chat Completions `usage` object. OpenAI prompt tokens
    /// include cache hits; the cached part is stored separately so that the
    /// generated `total_tokens` column (input + output + cached) matches the
    /// provider's total.
    fn apply_openai_usage(&mut self, usage: &Value) {
        let cached = token_value(
            usage
                .get("prompt_tokens_details")
                .and_then(|details| details.get("cached_tokens")),
        );
        if let Some(prompt) = token_value(usage.get("prompt_tokens")) {
            self.input_tokens = Some(prompt.saturating_sub(cached.unwrap_or(0)));
        }
        update_token(&mut self.output_tokens, usage.get("completion_tokens"));
        if cached.is_some() {
            self.cached_tokens = cached;
        }
    }

    /// Apply an OpenAI Responses `usage` object, splitting cached input out of
    /// `input_tokens` like [`Self::apply_openai_usage`].
    fn apply_openai_responses_usage(&mut self, usage: &Value) {
        let cached = token_value(
            usage
                .get("input_tokens_details")
                .and_then(|details| details.get("cached_tokens")),
        );
        if let Some(input) = token_value(usage.get("input_tokens")) {
            self.input_tokens = Some(input.saturating_sub(cached.unwrap_or(0)));
        }
        update_token(&mut self.output_tokens, usage.get("output_tokens"));
        if cached.is_some() {
            self.cached_tokens = cached;
        }
    }

    /// Apply the usage and status of an OpenAI Responses response object.
    fn apply_openai_responses_response(&mut self, response: &Value) {
        if let Some(usage) = response.get("usage") {
            self.apply_openai_responses_usage(usage);
        }
        if let Some(reason) = response
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str)
            .or_else(|| response.get("status").and_then(Value::as_str))
        {
            self.stop_reason = Some(reason.to_owned());
        }
    }

    /// Extract usage and stop reason from a non-streaming response.
    fn from_message(endpoint: Endpoint, value: &Value) -> Self {
        let mut usage = Self::default();
        match endpoint {
            Endpoint::AnthropicMessages => {
                if let Some(object) = value.get("usage") {
                    usage.apply_anthropic_usage(object);
                }
                usage.stop_reason = value
                    .get("stop_reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Endpoint::OpenAiChatCompletions => usage.apply_openai_chunk(value),
            Endpoint::OpenAiResponses => usage.apply_openai_responses_response(value),
            // The count_tokens response carries only `input_tokens`, which is
            // not generation usage and is not recorded.
            Endpoint::AnthropicCountTokens => {}
        }
        usage
    }

    /// Apply a streaming `message_start` event.
    fn apply_message_start(&mut self, message: &Value) {
        if let Some(usage) = message.get("usage") {
            self.apply_anthropic_usage(usage);
        }
        if let Some(stop_reason) = message.get("stop_reason").and_then(Value::as_str) {
            self.stop_reason = Some(stop_reason.to_owned());
        }
    }

    /// Apply a streaming `message_delta` event.
    fn apply_message_delta(&mut self, value: &Value) {
        if let Some(usage) = value.get("usage") {
            self.apply_anthropic_usage(usage);
        }
        if let Some(stop_reason) = value
            .get("delta")
            .and_then(|delta| delta.get("stop_reason"))
            .and_then(Value::as_str)
        {
            self.stop_reason = Some(stop_reason.to_owned());
        }
    }

    /// Apply an OpenAI Chat Completions streaming chunk.
    fn apply_openai_chunk(&mut self, value: &Value) {
        if let Some(usage) = value.get("usage").filter(|usage| usage.is_object()) {
            self.apply_openai_usage(usage);
        }
        self.apply_openai_choices(value);
    }

    /// Apply the finish reasons of an OpenAI response or streaming chunk.
    fn apply_openai_choices(&mut self, value: &Value) {
        let Some(choices) = value.get("choices").and_then(Value::as_array) else {
            return;
        };
        for choice in choices {
            if let Some(stop_reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.stop_reason = Some(stop_reason.to_owned());
            }
        }
    }

    /// Cost of this usage under `pricing`, in the global currency.
    ///
    /// Returns `None` when the response carried no usage information.
    pub(super) fn cost(
        &self,
        pricing: &Pricing,
        model: &str,
        at: DateTime<Utc>,
    ) -> Option<Decimal> {
        billing::cost(
            pricing,
            model,
            at,
            self.input_tokens,
            self.cached_tokens,
            self.output_tokens,
        )
    }
}

/// Incremental parser of provider SSE usage events.
struct UsageParser {
    buffer: Vec<u8>,
    endpoint: Endpoint,
    usage: MessageUsage,
}

impl UsageParser {
    fn new(endpoint: Endpoint) -> Self {
        Self {
            buffer: Vec::new(),
            endpoint,
            usage: MessageUsage::default(),
        }
    }

    /// Feed a body chunk, consuming complete SSE events.
    fn feed(&mut self, chunk: &[u8]) {
        let Self {
            buffer,
            endpoint,
            usage,
        } = self;
        buffer.extend_from_slice(chunk);
        take_complete_events(buffer, |event| {
            process_usage(*endpoint, usage, event);
        });
    }

    /// Return the usage parsed so far.
    fn take_usage(&mut self) -> MessageUsage {
        std::mem::take(&mut self.usage)
    }
}

/// Parse one complete SSE event into `usage`.
fn process_usage(endpoint: Endpoint, usage: &mut MessageUsage, event: &[u8]) {
    let Ok(event) = std::str::from_utf8(event) else {
        return;
    };
    match endpoint {
        Endpoint::AnthropicMessages => process_anthropic_usage(usage, event),
        Endpoint::OpenAiChatCompletions => process_openai_usage(usage, event),
        Endpoint::OpenAiResponses => process_openai_responses_usage(usage, event),
        // count_tokens never streams.
        Endpoint::AnthropicCountTokens => {}
    }
}

fn process_anthropic_usage(usage: &mut MessageUsage, event: &str) {
    for line in event.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        // Skip the content delta events, which make up most of the stream.
        if !data.contains("message_start") && !data.contains("message_delta") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                if let Some(message) = value.get("message") {
                    usage.apply_message_start(message);
                }
            }
            Some("message_delta") => usage.apply_message_delta(&value),
            _ => {}
        }
    }
}

fn process_openai_usage(usage: &mut MessageUsage, event: &str) {
    for line in event.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" || !openai_chunk_interesting(data) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        usage.apply_openai_chunk(&value);
    }
}

/// Parse OpenAI Responses SSE events for the terminal `response` snapshot.
fn process_openai_responses_usage(usage: &mut MessageUsage, event: &str) {
    for line in event.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || !data.contains("\"usage\"") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let Some(response) = value.get("response") else {
            continue;
        };
        usage.apply_openai_responses_response(response);
    }
}

/// Whether an OpenAI chunk may carry usage or a non-null finish reason.
///
/// Most content chunks contain only null values for both fields, so this
/// avoids parsing the whole event tree for every streamed token. Content text
/// that happens to contain the same bytes only causes an extra parse, never a
/// missed field.
fn openai_chunk_interesting(data: &str) -> bool {
    data.contains("\"usage\":{")
        || data.contains("\"usage\": {")
        || data.contains("\"finish_reason\":\"")
        || data.contains("\"finish_reason\": \"")
}

/// Consume complete SSE events from `buffer`, then remove them.
pub(crate) fn take_complete_events(buffer: &mut Vec<u8>, mut f: impl FnMut(&[u8])) {
    let mut consumed = 0;
    while let Some((end, separator)) = event_boundary(&buffer[consumed..]) {
        let start = consumed;
        consumed += end + separator;
        f(&buffer[start..consumed]);
    }
    if consumed > 0 {
        buffer.drain(..consumed);
    }
}

/// End of the first SSE event in `buffer`: data end and separator length.
fn event_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    (0..buffer.len()).find_map(|index| {
        if buffer[index..].starts_with(b"\r\n\r\n") {
            Some((index, 4))
        } else if buffer[index..].starts_with(b"\n\n") {
            Some((index, 2))
        } else {
            None
        }
    })
}

/// Anthropic API version used when the client did not provide one.
pub(crate) const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Forward `request` to its upstream through [`forward_http`].
pub(super) async fn forward(
    sauron: &Sauron,
    global: &GlobalState,
    request: ForwardRequest<'_>,
) -> Result<ForwardOutcome, ForwardError> {
    forward_http(sauron, global, request).await
}

/// Forward `request` to `{base_url}/{endpoint path}` with the upstream API key,
/// replacing the model. The idle and total time are bounded by `idle_timeout`
/// and `timeout`.
async fn forward_http(
    sauron: &Sauron,
    global: &GlobalState,
    request: ForwardRequest<'_>,
) -> Result<ForwardOutcome, ForwardError> {
    let ForwardRequest {
        upstream,
        model,
        payload,
        conversion,
        headers,
        stream,
        log,
        vkey_id,
        vkey_quota,
        started_at,
        session,
        lease,
    } = request;
    let upstream_endpoint = conversion.upstream;
    let stream_usage = conversion::stream_usage(&payload, conversion.request);
    let options = conversion::options(stream_usage);
    let (payload, hide_usage) = if conversion.is_native() {
        let mut payload = payload;
        let hide_usage = prepare_payload(upstream_endpoint, &mut payload, stream);
        (payload_bytes(payload, model), hide_usage)
    } else {
        let mut payload = payload;
        // Rewrite the model before conversion; nazgul preserves it across
        // formats, and its Chat encoder already forces stream usage.
        payload["model"] = Value::String(model.to_owned());
        let (body, losses) =
            convert_input(payload, conversion, &options).map_err(ForwardError::conversion)?;
        log.add_losses(losses);
        (body.into_bytes(), false)
    };
    let client = upstream_client(upstream.idle_timeout, upstream.timeout)
        .map_err(|err| ForwardError::upstream(&err))?;
    let payload_len = payload.len();
    let (sent_tx, sent_rx) = oneshot::channel();
    let body = reqwest::Body::wrap_stream(stream::once({
        let log = log.clone();
        let db = sauron.db.conn.clone();
        let memorydb = global.memorydb.clone();
        async move {
            log.mark_sent();
            let send_ms = log.send_ms();
            drop(tokio::spawn(async move {
                persist_sent(&db, memorydb, &log, send_ms).await;
                let _ = sent_tx.send(());
            }));
            Ok::<_, std::io::Error>(Bytes::from(payload))
        }
    }));
    let mut request = client
        .post(endpoint_url(
            upstream.base_url(upstream_endpoint),
            upstream_endpoint,
        ))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::CONTENT_LENGTH, payload_len.to_string())
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", upstream.api_key),
        )
        .body(body);
    if !conversion.is_native() {
        // Keep the body uncompressed so nazgul can decode it and the response
        // can drop `content-encoding`.
        request = request.header(reqwest::header::ACCEPT_ENCODING, "identity");
    }
    for name in forward_headers(upstream_endpoint.provider()) {
        if let Some(value) = headers.get(*name) {
            request = request.header(*name, value);
        }
    }
    if upstream_endpoint.provider() == Provider::Anthropic
        && !headers.contains_key("anthropic-version")
    {
        request = request.header("anthropic-version", ANTHROPIC_VERSION);
    }
    let send = request.send().await;
    // The request body records and persists `sent` as soon as hyper takes it
    // for writing; wait for that before later log transitions.
    if sent_rx.await.is_err() && send.is_ok() {
        // The body was never polled; fall back to the response time.
        mark_sent(sauron, global, log).await;
    }
    let mut response = send.map_err(|err| ForwardError::upstream(&err))?;

    let status = StatusCode::from_u16(response.status().as_u16())
        .expect("upstream returned an invalid status code");
    let sse = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let mut builder = response_builder(status, response.headers(), !conversion.is_native());
    if !status.is_success() {
        let body = response
            .bytes()
            .await
            .map_err(|err| ForwardError::upstream(&err))?;
        let error = String::from_utf8_lossy(&body).into_owned();
        let body = match convert_error_body(&body, conversion, &options) {
            Some((converted, converted_losses)) => {
                builder.insert_header((header::CONTENT_TYPE, "application/json"));
                log.add_losses(converted_losses);
                converted
            }
            None => body,
        };
        log.body_response(&body).await;
        return Ok(ForwardOutcome::Failure {
            response: builder.body(body),
            error,
        });
    }

    let Some(first) = response
        .chunk()
        .await
        .map_err(|err| ForwardError::upstream(&err))?
    else {
        return Ok(ForwardOutcome::Success {
            response: builder.body(Bytes::new()),
            usage: MessageUsage::default(),
        });
    };
    mark_outputting(sauron, global, log).await;

    if stream && (sse || conversion.is_native()) {
        let converter = if sse && !conversion.is_native() {
            let upstream_format =
                Format::try_from(conversion.upstream).map_err(ForwardError::output_conversion)?;
            let request_format =
                Format::try_from(conversion.request).map_err(ForwardError::output_conversion)?;
            Some(
                StreamConverter::new(Direction::Output, upstream_format, request_format, options)
                    .map_err(ForwardError::output_conversion)?,
            )
        } else {
            None
        };
        let first = stream::once(async move { Ok::<_, reqwest::Error>(first) });
        let stream = first.chain(response.bytes_stream());
        let stream = CompletionStream::new(
            stream,
            i32::from(status.as_u16()),
            sse,
            conversion,
            hide_usage,
            converter,
            StreamCompletion {
                session,
                upstream: upstream.clone(),
                log: log.clone(),
                db: sauron.db.conn.clone(),
                memorydb: global.memorydb.clone(),
                model: model.to_owned(),
                started_at,
                vkey_id,
                vkey_quota: vkey_quota.clone(),
                // The lease belongs to the stream from here on; buffered
                // returns release it when this function returns.
                lease,
            },
        );
        // Log the bytes actually sent to the client, after protocol conversion.
        let body_log = log.body_handle();
        let stream = stream.then(move |item| {
            let body_log = body_log.clone();
            async move {
                if let (Some(body_log), Ok(chunk)) = (&body_log, &item) {
                    body_log.response(chunk).await;
                }
                item
            }
        });
        return Ok(ForwardOutcome::Streaming(builder.streaming(stream)));
    }

    let rest = response
        .bytes()
        .await
        .map_err(|err| ForwardError::upstream(&err))?;
    let body = if rest.is_empty() {
        first
    } else {
        let mut body = Vec::with_capacity(first.len() + rest.len());
        body.extend_from_slice(&first);
        body.extend_from_slice(&rest);
        Bytes::from(body)
    };
    let usage = if upstream_endpoint.is_generation() {
        serde_json::from_slice::<Value>(&body)
            .map(|value| MessageUsage::from_message(upstream_endpoint, &value))
            .unwrap_or_default()
    } else {
        // Non-generation endpoints (token counting) report no usage.
        MessageUsage::default()
    };
    let (body, response_losses, is_stream) =
        convert_output(body, conversion, &options).map_err(ForwardError::output_conversion)?;
    if !conversion.is_native() {
        builder.insert_header((
            header::CONTENT_TYPE,
            if is_stream {
                "text/event-stream"
            } else {
                "application/json"
            },
        ));
    }
    log.add_losses(response_losses);
    log.body_response(&body).await;
    Ok(ForwardOutcome::Success {
        response: builder.body(body),
        usage,
    })
}

/// Convert a client request body to the upstream protocol; `model` is already
/// rewritten and nazgul preserves it.
fn convert_input(
    payload: Value,
    conversion: Conversion,
    options: &ConversionOptions,
) -> Result<(String, Vec<Loss>), String> {
    let body = serde_json::to_string(&payload).map_err(|err| err.to_string())?;
    let request = Format::try_from(conversion.request).map_err(str::to_owned)?;
    let upstream = Format::try_from(conversion.upstream).map_err(str::to_owned)?;
    let output = nazgul::convert_with_options(Direction::Input, request, upstream, &body, options)
        .map_err(|err| err.to_string())?;
    Ok((output.body, output.losses))
}

/// Convert an upstream body from `conversion.upstream` to the client protocol.
fn convert_body(
    body: &str,
    conversion: Conversion,
    options: &ConversionOptions,
) -> Result<(Bytes, Vec<Loss>, bool), String> {
    let upstream = Format::try_from(conversion.upstream).map_err(str::to_owned)?;
    let request = Format::try_from(conversion.request).map_err(str::to_owned)?;
    let output = nazgul::convert_with_options(Direction::Output, upstream, request, body, options)
        .map_err(|err| err.to_string())?;
    Ok((Bytes::from(output.body), output.losses, output.is_stream))
}

/// Convert an upstream response body to the client protocol, returning the
/// body, its losses and whether it is an SSE stream.
fn convert_output(
    body: Bytes,
    conversion: Conversion,
    options: &ConversionOptions,
) -> Result<(Bytes, Vec<Loss>, bool), String> {
    if conversion.is_native() || body.is_empty() {
        return Ok((body, Vec::new(), false));
    }
    let body =
        std::str::from_utf8(&body).map_err(|_| "response body is not valid UTF-8".to_owned())?;
    convert_body(body, conversion, options)
}

/// Convert a non-success upstream body, keeping it raw when it is not JSON.
fn convert_error_body(
    body: &[u8],
    conversion: Conversion,
    options: &ConversionOptions,
) -> Option<(Bytes, Vec<Loss>)> {
    if conversion.is_native() || body.is_empty() {
        return None;
    }
    let body = std::str::from_utf8(body).ok()?;
    let trimmed = body.trim_start();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }
    convert_body(body, conversion, options)
        .ok()
        .map(|(body, losses, _)| (body, losses))
}

/// Stream forwarding the upstream body and completing `log` when it ends (or
/// is dropped), where `output_ms` covers the whole output.
struct CompletionStream<S> {
    inner: Pin<Box<S>>,
    done: bool,
    /// Upstream body ended or failed; pending client chunks may still remain.
    upstream_done: bool,
    status_code: i32,
    sse: bool,
    conversion: Conversion,
    error: Option<String>,
    usage: UsageParser,
    /// Protocol converter for non-native streams; `None` for native streams.
    converter: Option<StreamConverter>,
    filter: Option<UsageEventFilter>,
    pending: VecDeque<Bytes>,
    completion: StreamCompletion,
}

/// Context used to complete a streamed request.
struct StreamCompletion {
    session: Option<SessionCache>,
    upstream: upstream_llms::Model,
    log: RequestLogContext,
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
    /// Model sent to the upstream, used for pricing.
    model: String,
    /// Time at which this attempt started.
    started_at: DateTime<Utc>,
    /// Virtual key of the request.
    vkey_id: HyUuid,
    /// Quota configuration of the virtual key.
    vkey_quota: VirtualKeyQuota,
    /// Scheduler lease of this attempt; released when the stream ends or is
    /// dropped.
    lease: Option<SlotLease>,
}

impl<S> CompletionStream<S> {
    fn new(
        inner: S,
        status_code: i32,
        sse: bool,
        conversion: Conversion,
        hide_usage: bool,
        converter: Option<StreamConverter>,
        completion: StreamCompletion,
    ) -> Self {
        completion.log.defer_completion();
        Self {
            inner: Box::pin(inner),
            done: false,
            upstream_done: false,
            status_code,
            sse,
            conversion,
            error: None,
            usage: UsageParser::new(conversion.upstream),
            converter,
            // The forced usage chunk is only meaningful for native Chat streams;
            // a converter needs the raw chunk to map usage to the target protocol.
            filter: (sse && hide_usage && conversion.is_native()).then(UsageEventFilter::new),
            pending: VecDeque::new(),
            completion,
        }
    }

    /// Record a conversion failure and return the client-protocol error event.
    fn conversion_error(&mut self, err: impl std::fmt::Display) -> Bytes {
        let message = format!("protocol conversion failed: {err}");
        self.error = Some(message.clone());
        self.upstream_done = true;
        sse_error_event(self.conversion.request, &message)
    }

    fn complete(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        // The upstream output ended (normally, on error, or because the body
        // was dropped): free the scheduler slot before the completion task.
        drop(self.completion.lease.take());
        if let Some(converter) = self.converter.as_mut() {
            self.completion.log.add_losses(converter.take_losses());
        }
        let status_code = self.status_code;
        let error = self.error.take();
        let attempt = match &error {
            Some(error) => route_cache::UpstreamAttempt::Failure {
                error: error.clone(),
            },
            None => route_cache::UpstreamAttempt::Success,
        };
        let cache_session = error.is_none();
        let session = self.completion.session.take();
        let mut upstream = std::mem::take(&mut self.completion.upstream);
        let log = self.completion.log.clone();
        let db = self.completion.db.clone();
        let memorydb = self.completion.memorydb.clone();
        let model = self.completion.model.clone();
        let started_at = self.completion.started_at;
        let vkey_id = self.completion.vkey_id;
        let vkey_quota = self.completion.vkey_quota.clone();
        let usage = self.usage.take_usage();
        let cost = usage.cost(&upstream.pricing, &model, started_at);
        drop(tokio::spawn(async move {
            if cache_session
                && let Some(session) = session
                && let Err(err) = session::set(
                    &memorydb,
                    session.request_endpoint,
                    session.vkid,
                    &session.session_id,
                    &session.route,
                    session.ttl,
                )
                .await
            {
                warn!(error = %err, "failed to cache gateway session route");
            }
            if let Err(err) =
                route_cache::record_upstream_attempt(&db, &memorydb, &mut upstream, attempt).await
            {
                warn!(
                    upstream = %upstream.name,
                    error = %err,
                    "failed to record upstream attempt"
                );
            }
            let output_ms = log.output_ms();
            let service = RequestLogService::new(&db, memorydb);
            if let Err(err) = log
                .mark_completed(
                    &service,
                    CompletedLog {
                        status_code: Some(status_code),
                        error,
                        // Filled from the request log context on completion.
                        losses: None,
                        stop_reason: usage.stop_reason,
                        input_tokens: usage.input_tokens,
                        output_tokens: usage.output_tokens,
                        cached_tokens: usage.cached_tokens,
                        cost,
                        output_ms,
                    },
                )
                .await
            {
                warn!(
                    id = %log.id(),
                    error = %err,
                    "failed to complete gateway request log"
                );
            }
            if let Some(cost) = cost
                && let Err(err) = billing::record_usage(
                    &db,
                    vkey_id,
                    &vkey_quota,
                    upstream.id,
                    &upstream.quota,
                    cost,
                    started_at,
                )
                .await
            {
                warn!(
                    id = %log.id(),
                    error = %err,
                    "failed to record gateway usage"
                );
            }
        }));
    }
}

impl<S> Stream for CompletionStream<S>
where
    S: Stream<Item = Result<Bytes, reqwest::Error>>,
{
    type Item = Result<Bytes, reqwest::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if let Some(chunk) = this.pending.pop_front() {
            return Poll::Ready(Some(Ok(chunk)));
        }
        if this.done {
            return Poll::Ready(None);
        }
        if this.upstream_done {
            this.complete();
            return Poll::Ready(None);
        }
        loop {
            match this.inner.as_mut().poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if this.sse {
                        this.usage.feed(&chunk);
                    }
                    if let Some(converter) = this.converter.as_mut() {
                        match converter.push(&chunk) {
                            Ok(output) => {
                                if output.is_empty() {
                                    // The converter buffered a partial source
                                    // event; poll for more data.
                                    continue;
                                }
                                return Poll::Ready(Some(Ok(Bytes::from(output))));
                            }
                            Err(err) => {
                                let event = this.conversion_error(err);
                                return Poll::Ready(Some(Ok(event)));
                            }
                        }
                    }
                    if let Some(filter) = this.filter.as_mut() {
                        filter.push(&chunk, &mut this.pending);
                        if let Some(chunk) = this.pending.pop_front() {
                            return Poll::Ready(Some(Ok(chunk)));
                        }
                        // The whole chunk was buffered, filtered out, or split
                        // into events; poll for more data.
                        continue;
                    }
                    return Poll::Ready(Some(Ok(chunk)));
                }
                Poll::Ready(Some(Err(err))) => {
                    this.error = Some(error_chain(&err));
                    this.upstream_done = true;
                    if this.sse {
                        // Turn the broken stream into a protocol error event
                        // so the client can tell the reply failed.
                        let message = this.error.clone().unwrap_or_default();
                        let event = sse_error_event(this.conversion.request, &message);
                        return Poll::Ready(Some(Ok(event)));
                    } else {
                        return Poll::Ready(Some(Err(err)));
                    }
                }
                Poll::Ready(None) => {
                    this.upstream_done = true;
                    if let Some(converter) = this.converter.as_mut() {
                        match converter.finish() {
                            Ok(output) => {
                                if !output.is_empty() {
                                    this.pending.push_back(Bytes::from(output));
                                }
                            }
                            Err(err) => {
                                let event = this.conversion_error(err);
                                this.pending.push_back(event);
                            }
                        }
                    }
                    if let Some(filter) = this.filter.as_mut() {
                        filter.finish(&mut this.pending);
                    }
                    if let Some(chunk) = this.pending.pop_front() {
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    this.complete();
                    return Poll::Ready(None);
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S> Drop for CompletionStream<S> {
    fn drop(&mut self) {
        self.complete();
    }
}

/// Buffer that hides the usage-only SSE chunk that the gateway forced into an
/// OpenAI stream.
struct UsageEventFilter {
    buffer: Vec<u8>,
}

impl UsageEventFilter {
    fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    /// Append `chunk` and queue the surviving events as one body chunk.
    fn push(&mut self, chunk: &[u8], out: &mut VecDeque<Bytes>) {
        self.buffer.extend_from_slice(chunk);
        let mut output = Vec::new();
        take_complete_events(&mut self.buffer, |event| {
            append_usage_filtered(event, &mut output);
        });
        if !output.is_empty() {
            out.push_back(Bytes::from(output));
        }
    }

    /// Pass a trailing incomplete event through when the stream ends.
    fn finish(&mut self, out: &mut VecDeque<Bytes>) {
        if !self.buffer.is_empty() {
            out.push_back(Bytes::from(std::mem::take(&mut self.buffer)));
        }
    }
}

/// Append one SSE event to `output`, minus gateway-forced usage: a usage-only
/// chunk is dropped, and a `usage` field attached to a content chunk is removed.
/// Events with other SSE fields or unexpected shapes pass through unchanged.
fn append_usage_filtered(event: &[u8], output: &mut Vec<u8>) {
    let text = String::from_utf8_lossy(event);
    let mut data = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("data:") {
            if data.replace(value.trim()).is_some() {
                // More than one data line: leave the event untouched.
                output.extend_from_slice(event);
                return;
            }
        } else if !line.trim().is_empty() {
            // Preserve events that use other SSE fields.
            output.extend_from_slice(event);
            return;
        }
    }
    let Some(data) = data else {
        output.extend_from_slice(event);
        return;
    };
    if data.is_empty()
        || data == "[DONE]"
        || !data.contains("\"usage\"")
        || data.contains("\"usage\":null")
        || data.contains("\"usage\": null")
    {
        output.extend_from_slice(event);
        return;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(data) else {
        output.extend_from_slice(event);
        return;
    };
    let Some(object) = value.as_object_mut() else {
        output.extend_from_slice(event);
        return;
    };
    if !object.get("usage").is_some_and(Value::is_object) {
        output.extend_from_slice(event);
        return;
    }
    let empty_choices = object
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| choices.is_empty());
    if empty_choices {
        return;
    }
    object.remove("usage");
    let Ok(data) = serde_json::to_vec(&value) else {
        output.extend_from_slice(event);
        return;
    };
    output.extend_from_slice(b"data: ");
    output.extend_from_slice(&data);
    output.extend_from_slice(b"\n\n");
}

/// Client headers forwarded to `provider`; account identity headers are not
/// forwarded because the upstream always uses its own key.
fn forward_headers(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Anthropic => &["anthropic-version", "anthropic-beta"],
        Provider::OpenAI => &[],
    }
}

/// Force `stream_options.include_usage` for OpenAI Chat streams so usage is
/// available for request logs; other options are preserved and malformed values
/// are left for the upstream. Returns whether the option was added, in which
/// case the extra usage is hidden from the client.
fn prepare_payload(endpoint: Endpoint, payload: &mut Value, stream: bool) -> bool {
    if endpoint != Endpoint::OpenAiChatCompletions
        || !stream
        || conversion::include_usage_requested(payload)
    {
        return false;
    }
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    match object.get_mut("stream_options") {
        None | Some(Value::Null) => {
            object.insert(
                "stream_options".to_owned(),
                serde_json::json!({"include_usage": true}),
            );
            true
        }
        Some(Value::Object(options)) => {
            options.insert("include_usage".to_owned(), Value::Bool(true));
            true
        }
        Some(_) => false,
    }
}

/// URL of `endpoint` under `base_url`; only trailing `/` is normalized, so the
/// API prefix (`/v1`) is up to the configured upstream.
pub(crate) fn endpoint_url(base_url: &str, endpoint: Endpoint) -> String {
    format!("{}/{}", base_url.trim_end_matches('/'), endpoint.path())
}

/// Build an HTTP client bounded by `idle_timeout` and `timeout`; a fresh client
/// per request means connection pools are not shared.
pub(crate) fn upstream_client(
    idle_timeout: i32,
    timeout: i32,
) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .read_timeout(Duration::from_secs(idle_timeout as u64))
        .timeout(Duration::from_secs(timeout as u64))
        .build()
}

/// Serialize the request body, rewriting `model`.
fn payload_bytes(mut payload: Value, model: &str) -> Vec<u8> {
    payload["model"] = Value::String(model.to_owned());
    serde_json::to_vec(&payload).expect("request payload is not serializable")
}

/// Headers not copied from the upstream response: hop-by-hop headers,
/// `content-length` (recomputed) and `server` (fingerprinting). `content-encoding`
/// is kept because the body is forwarded undecompressed.
const SKIP_RESPONSE_HEADERS: [&str; 11] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "date",
    "server",
];

/// Build a response carrying the forwardable upstream headers.
/// `skip_content_encoding` is set when a conversion re-serialized the body.
pub(crate) fn response_builder(
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
    skip_content_encoding: bool,
) -> HttpResponseBuilder {
    let mut response = HttpResponse::build(status);
    for (name, value) in headers {
        if SKIP_RESPONSE_HEADERS.contains(&name.as_str())
            || (skip_content_encoding && name.as_str() == "content-encoding")
        {
            continue;
        }
        let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) else {
            continue;
        };
        response.insert_header((name, value));
    }
    response
}

/// Format `err` together with its source chain.
pub(crate) fn error_chain(err: &dyn std::error::Error) -> String {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(err) = source {
        message.push_str(": ");
        message.push_str(&err.to_string());
        source = err.source();
    }
    message
}

/// Record that the request was sent to the upstream.
async fn mark_sent(sauron: &Sauron, global: &GlobalState, log: &RequestLogContext) {
    log.mark_sent();
    let send_ms = log.send_ms();
    persist_sent(&sauron.db.conn, global.memorydb.clone(), log, send_ms).await;
}

/// Persist the `sent` stage with `send_ms`.
async fn persist_sent(
    db: &DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
    log: &RequestLogContext,
    send_ms: Option<i32>,
) {
    if let Err(err) = RequestLogService::new(db, memorydb)
        .mark_sent(log.id(), SentLog { send_ms }, log.cache_ttl())
        .await
    {
        warn!(
            id = %log.id(),
            error = %err,
            "failed to mark gateway request log sent"
        );
    }
}

/// Record that the upstream produced its first body chunk.
async fn mark_outputting(sauron: &Sauron, global: &GlobalState, log: &RequestLogContext) {
    let ttft_ms = log.ttft_ms();
    log.mark_outputting();
    if let Err(err) = RequestLogService::new(&sauron.db.conn, global.memorydb.clone())
        .mark_outputting(log.id(), OutputtingLog { ttft_ms }, log.cache_ttl())
        .await
    {
        warn!(
            id = %log.id(),
            error = %err,
            "failed to mark gateway request log outputting"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use actix_cloud::actix_web::{
        http::{StatusCode, header},
        web::Bytes,
    };
    use serde_json::Value;

    use super::{
        Conversion, MessageUsage, UsageEventFilter, UsageParser, append_usage_filtered,
        convert_error_body, convert_input, convert_output, endpoint_url, error_chain,
        forward_headers, payload_bytes, prepare_payload, response_builder,
    };
    use crate::core::{
        conversion,
        entity::upstream_llms::{Endpoint, Provider},
        gateway::error::sse_error_event,
    };

    #[test]
    fn builds_upstream_endpoints() {
        let cases = [
            (
                Endpoint::OpenAiChatCompletions,
                "https://api.openai.com",
                "https://api.openai.com/chat/completions",
            ),
            (
                Endpoint::OpenAiChatCompletions,
                "https://api.openai.com/",
                "https://api.openai.com/chat/completions",
            ),
            (
                Endpoint::OpenAiChatCompletions,
                "https://api.openai.com/v1",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                Endpoint::OpenAiResponses,
                "https://api.openai.com/v1",
                "https://api.openai.com/v1/responses",
            ),
            (
                Endpoint::AnthropicMessages,
                "https://api.anthropic.com/v1",
                "https://api.anthropic.com/v1/messages",
            ),
            (
                Endpoint::AnthropicCountTokens,
                "https://api.anthropic.com/v1",
                "https://api.anthropic.com/v1/messages/count_tokens",
            ),
        ];
        for (endpoint, base_url, expected) in cases {
            assert_eq!(endpoint_url(base_url, endpoint), expected, "{base_url}");
        }
    }

    #[test]
    fn payload_rewrites_model() {
        let body = serde_json::json!({"model": "client-model", "max_tokens": 8});
        let payload: serde_json::Value =
            serde_json::from_slice(&payload_bytes(body, "upstream-model")).unwrap();
        assert_eq!(payload["model"], "upstream-model");
        assert_eq!(payload["max_tokens"], 8);
    }

    #[test]
    fn openai_chat_streams_force_include_usage() {
        let mut payload = serde_json::json!({"model": "m", "stream": true});
        assert!(prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            true
        ));
        assert_eq!(
            payload["stream_options"],
            serde_json::json!({"include_usage": true})
        );

        let mut payload = serde_json::json!({
            "model": "m",
            "stream": true,
            "stream_options": {"include_usage": false, "include_obfuscation": true}
        });
        assert!(prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            true
        ));
        assert_eq!(
            payload["stream_options"],
            serde_json::json!({"include_usage": true, "include_obfuscation": true})
        );

        let mut payload = serde_json::json!({"model": "m", "stream": true, "stream_options": null});
        assert!(prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            true
        ));
        assert_eq!(
            payload["stream_options"],
            serde_json::json!({"include_usage": true})
        );
    }

    #[test]
    fn client_requested_usage_is_not_hidden_or_rewritten() {
        let mut payload = serde_json::json!({
            "model": "m",
            "stream": true,
            "stream_options": {"include_usage": true}
        });
        assert!(!prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            true
        ));
        assert_eq!(
            payload["stream_options"],
            serde_json::json!({"include_usage": true})
        );
    }

    #[test]
    fn payload_preparation_leaves_other_cases_untouched() {
        let mut payload = serde_json::json!({"model": "m", "stream": true});
        assert!(!prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            false
        ));
        assert!(payload.get("stream_options").is_none());

        let mut payload = serde_json::json!({"model": "m", "stream": true});
        assert!(!prepare_payload(
            Endpoint::AnthropicMessages,
            &mut payload,
            true
        ));
        assert!(payload.get("stream_options").is_none());

        let mut payload =
            serde_json::json!({"model": "m", "stream": true, "stream_options": "bad"});
        assert!(!prepare_payload(
            Endpoint::OpenAiChatCompletions,
            &mut payload,
            true
        ));
        assert_eq!(payload["stream_options"], "bad");
    }

    #[test]
    fn forwards_protocol_headers() {
        assert_eq!(
            forward_headers(Provider::Anthropic),
            ["anthropic-version", "anthropic-beta"]
        );
        assert!(forward_headers(Provider::OpenAI).is_empty());
    }

    #[test]
    fn extracts_usage_from_buffered_message() {
        let value = serde_json::json!({
            "type": "message",
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 12,
                "output_tokens": 34,
                "cache_read_input_tokens": 5,
            },
        });
        let usage = MessageUsage::from_message(Endpoint::AnthropicMessages, &value);
        assert_eq!(usage.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.output_tokens, Some(34));
        assert_eq!(usage.cached_tokens, Some(5));
    }

    #[test]
    fn ignores_count_tokens_input_tokens_as_usage() {
        let value = serde_json::json!({"input_tokens": 42});
        let usage = MessageUsage::from_message(Endpoint::AnthropicCountTokens, &value);
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.cached_tokens, None);
        assert_eq!(usage.stop_reason, None);
    }

    #[test]
    fn extracts_usage_from_buffered_openai_completion() {
        let value = serde_json::json!({
            "object": "chat.completion",
            "choices": [{"index": 0, "finish_reason": "stop"}],
            "usage": {
                "prompt_tokens": 12,
                "completion_tokens": 34,
                "total_tokens": 46,
                "prompt_tokens_details": {"cached_tokens": 5},
            },
        });
        let usage = MessageUsage::from_message(Endpoint::OpenAiChatCompletions, &value);
        assert_eq!(usage.stop_reason.as_deref(), Some("stop"));
        assert_eq!(usage.input_tokens, Some(7));
        assert_eq!(usage.output_tokens, Some(34));
        assert_eq!(usage.cached_tokens, Some(5));
    }

    #[test]
    fn parses_usage_from_stream_events() {
        let mut parser = UsageParser::new(Endpoint::AnthropicMessages);
        parser.feed(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\
              \"usage\":{\"input_tokens\":7,\"cache_read_input_tokens\":2}}}\n\n",
        );
        // The second event is split across two chunks.
        parser.feed(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\
              \"delta\":{\"stop_reason\":\"max_tokens\"},\"usa",
        );
        parser.feed(b"ge\":{\"output_tokens\":9}}\n\n");

        let usage = parser.take_usage();
        assert_eq!(usage.stop_reason.as_deref(), Some("max_tokens"));
        assert_eq!(usage.input_tokens, Some(7));
        assert_eq!(usage.output_tokens, Some(9));
        assert_eq!(usage.cached_tokens, Some(2));
    }

    #[test]
    fn parses_usage_from_openai_stream_events() {
        let mut parser = UsageParser::new(Endpoint::OpenAiChatCompletions);
        // A content chunk followed by the final usage-only chunk split across
        // two feeds, then the terminator.
        parser.feed(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\
              \"finish_reason\":null}],\"usage\":null}\n\n",
        );
        parser.feed(b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,");
        parser
            .feed(b"\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":2}}}\n\n");
        parser.feed(b"data: [DONE]\n\n");

        let usage = parser.take_usage();
        assert_eq!(usage.input_tokens, Some(5));
        assert_eq!(usage.output_tokens, Some(9));
        assert_eq!(usage.cached_tokens, Some(2));
        assert_eq!(usage.stop_reason, None);
    }

    #[test]
    fn parses_openai_finish_reason_from_a_content_chunk() {
        let mut parser = UsageParser::new(Endpoint::OpenAiChatCompletions);
        parser.feed(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\
              \"usage\":null}\n\n",
        );
        assert_eq!(
            parser.take_usage().stop_reason.as_deref(),
            Some("tool_calls")
        );
    }

    #[test]
    fn filters_usage_only_openai_events() {
        let usage =
            b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n";
        let content = b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\
                        \"finish_reason\":null}],\"usage\":null}\n\n";
        let mut filter = UsageEventFilter::new();
        let mut out = VecDeque::new();

        // Split the usage event across two chunks.
        filter.push(&usage[..20], &mut out);
        filter.push(&usage[20..], &mut out);
        assert!(out.is_empty());

        filter.push(content, &mut out);
        filter.push(b"data: [DONE]\n\n", &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out.pop_front().unwrap(), Bytes::from_static(content));
        assert_eq!(
            out.pop_front().unwrap(),
            Bytes::from_static(b"data: [DONE]\n\n")
        );
    }

    #[test]
    fn strips_usage_from_content_chunks() {
        let event = b"data: {\"choices\":[{\"finish_reason\":\"stop\"}],\
                      \"usage\":{\"prompt_tokens\":1}}\n\n";
        let mut filtered = Vec::new();
        append_usage_filtered(event, &mut filtered);
        let text = std::str::from_utf8(&filtered).unwrap();
        let data = text
            .strip_prefix("data: ")
            .unwrap()
            .strip_suffix("\n\n")
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(value["choices"][0]["finish_reason"], "stop");
        assert!(value.get("usage").is_none());
    }

    #[test]
    fn keeps_events_with_other_sse_fields_unchanged() {
        let event = b"event: message\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":1}}\n\n";
        let mut filtered = Vec::new();
        append_usage_filtered(event, &mut filtered);
        assert_eq!(filtered, event.to_vec());
    }

    #[test]
    fn formats_the_error_source_chain() {
        #[derive(Debug, thiserror::Error)]
        #[error("inner")]
        struct Inner;

        #[derive(Debug, thiserror::Error)]
        #[error("outer")]
        struct Outer(#[source] Inner);

        assert_eq!(error_chain(&Outer(Inner)), "outer: inner");
    }

    #[test]
    fn copies_only_forwardable_response_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "application/json".parse().unwrap(),
        );
        headers.insert(reqwest::header::RETRY_AFTER, "7".parse().unwrap());
        headers.insert(reqwest::header::CONTENT_LENGTH, "2".parse().unwrap());
        headers.insert(
            reqwest::header::TRANSFER_ENCODING,
            "chunked".parse().unwrap(),
        );

        let response = response_builder(StatusCode::OK, &headers, false).body(Bytes::new());
        assert!(response.headers().contains_key(header::CONTENT_TYPE));
        assert!(response.headers().contains_key("retry-after"));
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH));
        assert!(!response.headers().contains_key(header::TRANSFER_ENCODING));
    }

    #[test]
    fn renders_an_anthropic_sse_error_event() {
        let event = sse_error_event(Endpoint::AnthropicMessages, "boom");
        let text = std::str::from_utf8(&event).unwrap();
        let data = text
            .strip_prefix("event: error\ndata: ")
            .unwrap()
            .strip_suffix("\n\n")
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(value["type"], "error");
        assert_eq!(value["error"]["type"], "api_error");
        assert_eq!(value["error"]["message"], "boom");
    }

    #[test]
    fn renders_an_openai_sse_error_event() {
        let event = sse_error_event(Endpoint::OpenAiChatCompletions, "boom");
        let text = std::str::from_utf8(&event).unwrap();
        let data = text
            .strip_prefix("data: ")
            .unwrap()
            .strip_suffix("\n\n")
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(value["error"]["type"], "api_error");
        assert_eq!(value["error"]["message"], "boom");
        assert_eq!(value["error"]["param"], serde_json::Value::Null);
    }

    #[test]
    fn extracts_usage_from_buffered_responses_message() {
        let value = serde_json::json!({
            "object": "response",
            "status": "completed",
            "usage": {
                "input_tokens": 12,
                "output_tokens": 34,
                "input_tokens_details": {"cached_tokens": 5},
            },
        });
        let usage = MessageUsage::from_message(Endpoint::OpenAiResponses, &value);
        assert_eq!(usage.stop_reason.as_deref(), Some("completed"));
        assert_eq!(usage.input_tokens, Some(7));
        assert_eq!(usage.output_tokens, Some(34));
        assert_eq!(usage.cached_tokens, Some(5));
    }

    #[test]
    fn parses_usage_from_responses_stream_events() {
        let mut parser = UsageParser::new(Endpoint::OpenAiResponses);
        parser.feed(
            b"event: response.completed\ndata: {\"type\":\"response.completed\",\
              \"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":7,\
              \"output_tokens\":9,\"input_tokens_details\":{\"cached_tokens\":2}}}}\n\n",
        );

        let usage = parser.take_usage();
        assert_eq!(usage.stop_reason.as_deref(), Some("completed"));
        assert_eq!(usage.input_tokens, Some(5));
        assert_eq!(usage.output_tokens, Some(9));
        assert_eq!(usage.cached_tokens, Some(2));
    }

    #[test]
    fn renders_a_responses_sse_error_event() {
        let event = sse_error_event(Endpoint::OpenAiResponses, "boom");
        let text = std::str::from_utf8(&event).unwrap();
        let data = text
            .strip_prefix("event: error\ndata: ")
            .unwrap()
            .strip_suffix("\n\n")
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(value["type"], "error");
        assert_eq!(value["code"], "server_error");
        assert_eq!(value["message"], "boom");
        assert_eq!(value["param"], serde_json::Value::Null);
    }

    #[test]
    fn drops_content_encoding_when_converting() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::CONTENT_ENCODING, "gzip".parse().unwrap());
        let response = response_builder(StatusCode::OK, &headers, true).body(Bytes::new());
        assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    }

    #[test]
    fn converts_requests_to_the_upstream_protocol() {
        let payload = serde_json::json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
        });
        let conversion = Conversion {
            request: Endpoint::OpenAiChatCompletions,
            upstream: Endpoint::AnthropicMessages,
        };
        let options = conversion::options(nazgul::StreamUsage::Omit);
        let (converted, losses) = convert_input(payload, conversion, &options).unwrap();
        let converted: Value = serde_json::from_str(&converted).unwrap();
        assert_eq!(converted["model"], "m");
        assert!(converted["max_tokens"].is_number());
        assert!(
            losses
                .iter()
                .any(|loss| loss.kind == nazgul::LossKind::Synthesized)
        );
    }

    #[test]
    fn converts_buffered_responses_to_the_client_protocol() {
        let body = serde_json::to_vec(&serde_json::json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 0,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hi"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1},
        }))
        .unwrap();
        let conversion = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let options = conversion::options(nazgul::StreamUsage::Omit);
        let (body, _, is_stream) = convert_output(Bytes::from(body), conversion, &options).unwrap();
        assert!(!is_stream);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["type"], "message");
    }

    #[test]
    fn converts_error_bodies_to_the_client_protocol() {
        let body = br#"{"error":{"message":"bad","type":"invalid_request_error","param":null,"code":null}}"#;
        let conversion = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let options = conversion::options(nazgul::StreamUsage::Omit);
        let (body, _) = convert_error_body(body, conversion, &options).unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["type"], "error");
    }

    #[test]
    fn keeps_non_json_error_bodies_raw() {
        let conversion = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let options = conversion::options(nazgul::StreamUsage::Omit);
        assert!(convert_error_body(b"<html>boom</html>", conversion, &options).is_none());
    }
}
