//! Forwarding of gateway requests to upstream LLM providers.

use std::{
    collections::HashMap,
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
    memorydb::MemoryDB,
    state::GlobalState,
    tokio::{self, sync::oneshot},
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use futures_util::{Stream, StreamExt as _, stream};
use sea_orm::DatabaseConnection;
use serde_json::Value;

use crate::{
    api::Sauron,
    core::{
        entity::upstream_llms::{self, Provider},
        gateway::{
            error::GatewayError,
            logging::RequestLogContext,
            session::{self, SessionRoute},
        },
        request_log::{CompletedLog, OutputtingLog, SentLog, service::RequestLogService},
        route_cache,
    },
};

/// Client headers passed through to the upstream API.
const FORWARD_HEADERS: [&str; 2] = ["anthropic-version", "anthropic-beta"];

/// A gateway request to forward to its upstream.
pub(super) struct ForwardRequest<'a> {
    pub upstream: &'a upstream_llms::Model,
    /// Model that replaces the client-requested one.
    pub model: &'a str,
    /// Parsed request body; the model is rewritten before sending.
    pub payload: Value,
    pub headers: &'a HashMap<String, String>,
    pub stream: bool,
    pub log: &'a RequestLogContext,
    /// Session route to cache once a streaming response completes without
    /// error.
    pub session: Option<SessionCache>,
}

/// A session route to cache after a successful streaming response.
pub(super) struct SessionCache {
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
    /// The upstream returned a non-success response; `error` carries its body.
    Failure {
        response: HttpResponse,
        error: String,
    },
}

/// Token usage and stop reason of an Anthropic Messages response.
#[derive(Default)]
pub(super) struct MessageUsage {
    pub stop_reason: Option<String>,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    pub cached_tokens: Option<i32>,
}

impl MessageUsage {
    /// Apply a Messages API `usage` object.
    fn apply_usage(&mut self, usage: &Value) {
        if let Some(value) = usage.get("input_tokens").and_then(Value::as_i64) {
            self.input_tokens = i32::try_from(value).ok();
        }
        if let Some(value) = usage.get("output_tokens").and_then(Value::as_i64) {
            self.output_tokens = i32::try_from(value).ok();
        }
        if let Some(value) = usage.get("cache_read_input_tokens").and_then(Value::as_i64) {
            self.cached_tokens = i32::try_from(value).ok();
        }
    }

    /// Extract usage and stop reason from a non-streaming Messages response.
    fn from_message(value: &Value) -> Self {
        let mut usage = Self::default();
        if let Some(object) = value.get("usage") {
            usage.apply_usage(object);
        }
        usage.stop_reason = value
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        usage
    }

    /// Apply a streaming `message_start` event.
    fn apply_message_start(&mut self, message: &Value) {
        if let Some(usage) = message.get("usage") {
            self.apply_usage(usage);
        }
        if let Some(stop_reason) = message.get("stop_reason").and_then(Value::as_str) {
            self.stop_reason = Some(stop_reason.to_owned());
        }
    }

    /// Apply a streaming `message_delta` event.
    fn apply_message_delta(&mut self, value: &Value) {
        if let Some(usage) = value.get("usage") {
            self.apply_usage(usage);
        }
        if let Some(stop_reason) = value
            .get("delta")
            .and_then(|delta| delta.get("stop_reason"))
            .and_then(Value::as_str)
        {
            self.stop_reason = Some(stop_reason.to_owned());
        }
    }
}

/// Incremental parser of Anthropic SSE usage events.
#[derive(Default)]
struct UsageParser {
    buffer: Vec<u8>,
    usage: MessageUsage,
}

impl UsageParser {
    /// Feed a body chunk, consuming complete SSE events.
    fn feed(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
        while let Some((end, separator)) = event_boundary(&self.buffer) {
            let event: Vec<u8> = self.buffer.drain(..end + separator).collect();
            self.process(&event);
        }
    }

    /// Return the usage parsed so far.
    fn into_usage(self) -> MessageUsage {
        self.usage
    }

    fn process(&mut self, event: &[u8]) {
        let event = String::from_utf8_lossy(event);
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
                        self.usage.apply_message_start(message);
                    }
                }
                Some("message_delta") => self.usage.apply_message_delta(&value),
                _ => {}
            }
        }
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

/// Forward `request` to its upstream and return the upstream outcome.
///
/// Requests are dispatched by the upstream provider; only the Anthropic
/// Messages protocol is implemented so far.
pub(super) async fn forward(
    sauron: &Sauron,
    global: &GlobalState,
    request: ForwardRequest<'_>,
) -> Result<ForwardOutcome, GatewayError> {
    match request.upstream.provider {
        Provider::Anthropic => forward_anthropic(sauron, global, request).await,
        Provider::OpenAI => Err(GatewayError::Upstream(
            "openai upstream is not supported yet".to_owned(),
        )),
    }
}

/// Forward `request` to an Anthropic upstream and return its outcome.
///
/// The request is sent to `{base_url}/messages` with the upstream API key as a
/// bearer token, and the request model is replaced by the routed one. The idle
/// time between chunks and the total request time are bounded by the upstream
/// `idle_timeout` and `timeout` settings.
async fn forward_anthropic(
    sauron: &Sauron,
    global: &GlobalState,
    request: ForwardRequest<'_>,
) -> Result<ForwardOutcome, GatewayError> {
    let ForwardRequest {
        upstream,
        model,
        payload,
        headers,
        stream,
        log,
        session,
    } = request;
    let client = upstream_client(upstream.idle_timeout, upstream.timeout)
        .map_err(|err| GatewayError::Upstream(error_chain(&err)))?;
    let payload = payload_bytes(payload, model);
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
        .post(messages_url(&upstream.base_url))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::CONTENT_LENGTH, payload_len.to_string())
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", upstream.api_key),
        )
        .body(body);
    for name in FORWARD_HEADERS {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    let send = request.send().await;
    // The request body records and persists `sent` as soon as hyper takes it
    // for writing; wait for that before later log transitions.
    if sent_rx.await.is_err() && send.is_ok() {
        // The body was never polled; fall back to the response time.
        mark_sent(sauron, global, log).await;
    }
    let mut response = send.map_err(|err| GatewayError::Upstream(error_chain(&err)))?;

    let status = StatusCode::from_u16(response.status().as_u16())
        .expect("upstream returned an invalid status code");
    let sse = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let mut builder = response_builder(status, response.headers());
    if !status.is_success() {
        let body = response
            .bytes()
            .await
            .map_err(|err| GatewayError::Upstream(error_chain(&err)))?;
        let error = String::from_utf8_lossy(&body).into_owned();
        log.body_response(&body).await;
        return Ok(ForwardOutcome::Failure {
            response: builder.body(body),
            error,
        });
    }

    let Some(first) = response
        .chunk()
        .await
        .map_err(|err| GatewayError::Upstream(error_chain(&err)))?
    else {
        return Ok(ForwardOutcome::Success {
            response: builder.body(Bytes::new()),
            usage: MessageUsage::default(),
        });
    };
    mark_outputting(sauron, global, log).await;

    if stream {
        let first = stream::once(async move { Ok::<_, reqwest::Error>(first) });
        let stream = first.chain(response.bytes_stream());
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
        let stream = CompletionStream::new(
            stream,
            i32::from(status.as_u16()),
            sse,
            StreamCompletion {
                session,
                upstream: upstream.clone(),
                log: log.clone(),
                db: sauron.db.conn.clone(),
                memorydb: global.memorydb.clone(),
            },
        );
        return Ok(ForwardOutcome::Streaming(builder.streaming(stream)));
    }

    let rest = response
        .bytes()
        .await
        .map_err(|err| GatewayError::Upstream(error_chain(&err)))?;
    let body = if rest.is_empty() {
        first
    } else {
        let mut body = Vec::with_capacity(first.len() + rest.len());
        body.extend_from_slice(&first);
        body.extend_from_slice(&rest);
        Bytes::from(body)
    };
    let usage = serde_json::from_slice::<Value>(&body)
        .map(|value| MessageUsage::from_message(&value))
        .unwrap_or_default();
    log.body_response(&body).await;
    Ok(ForwardOutcome::Success {
        response: builder.body(body),
        usage,
    })
}

/// Stream forwarding the upstream body that completes `log` when it ends.
///
/// The request-log middleware skips completion for a deferred log, so the end
/// (or drop) of the body is where the log is completed and `output_ms` covers
/// the whole output.
struct CompletionStream<S> {
    inner: Pin<Box<S>>,
    done: bool,
    status_code: i32,
    sse: bool,
    error: Option<String>,
    usage: UsageParser,
    completion: StreamCompletion,
}

/// Context used to complete a streamed request.
struct StreamCompletion {
    session: Option<SessionCache>,
    upstream: upstream_llms::Model,
    log: RequestLogContext,
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
}

impl<S> CompletionStream<S> {
    fn new(inner: S, status_code: i32, sse: bool, completion: StreamCompletion) -> Self {
        completion.log.defer_completion();
        Self {
            inner: Box::pin(inner),
            done: false,
            status_code,
            sse,
            error: None,
            usage: UsageParser::default(),
            completion,
        }
    }

    fn complete(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        let status_code = self.status_code;
        let error = self.error.take();
        let cache_session = error.is_none();
        let upstream_error = error.clone();
        let session = self.completion.session.take();
        let mut upstream = std::mem::take(&mut self.completion.upstream);
        let log = self.completion.log.clone();
        let db = self.completion.db.clone();
        let memorydb = self.completion.memorydb.clone();
        let usage = std::mem::take(&mut self.usage).into_usage();
        drop(tokio::spawn(async move {
            if cache_session
                && let Some(session) = session
                && let Err(err) = session::set(
                    &memorydb,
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
                route_cache::set_upstream_last_error(&db, &memorydb, &mut upstream, upstream_error)
                    .await
            {
                warn!(
                    upstream = %upstream.name,
                    error = %err,
                    "failed to record upstream error"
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
                        stop_reason: usage.stop_reason,
                        input_tokens: usage.input_tokens,
                        output_tokens: usage.output_tokens,
                        cached_tokens: usage.cached_tokens,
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
        if this.done {
            return Poll::Ready(None);
        }
        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if this.sse {
                    this.usage.feed(&chunk);
                }
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(err))) => {
                this.error = Some(error_chain(&err));
                if this.sse {
                    // Turn the broken stream into an Anthropic error event so
                    // the client can tell the reply failed.
                    let message = this.error.clone().unwrap_or_default();
                    let event = sse_error_event(&message);
                    this.completion.log.body_try_response(&event);
                    this.complete();
                    Poll::Ready(Some(Ok(event)))
                } else {
                    Poll::Ready(Some(Err(err)))
                }
            }
            Poll::Ready(None) => {
                this.complete();
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S> Drop for CompletionStream<S> {
    fn drop(&mut self) {
        if !self.done && self.error.is_none() {
            self.error = Some("response body was dropped before completion".to_owned());
        }
        self.complete();
    }
}

/// Build the Anthropic SSE error event for `message`.
fn sse_error_event(message: &str) -> Bytes {
    let data = serde_json::json!({
        "type": "error",
        "error": {
            "type": "api_error",
            "message": message,
        },
    });
    Bytes::from(format!("event: error\ndata: {data}\n\n"))
}

/// URL of the Messages endpoint of `base_url`.
///
/// The base URL is only normalized by trimming trailing `/`; whether the API
/// prefix (`/v1`) is part of it is up to the configured upstream.
pub(crate) fn messages_url(base_url: &str) -> String {
    format!("{}/messages", base_url.trim_end_matches('/'))
}

/// Build an HTTP client bounded by the upstream `idle_timeout` and `timeout`.
///
/// A fresh client is created for every request, so connection pools are not
/// shared between requests.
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

/// Headers that must not be copied from the upstream response.
///
/// Hop-by-hop headers are connection-scoped, `content-length` is recomputed
/// for the rebuilt body, and `server` is not forwarded to avoid fingerprinting.
/// `content-encoding` is kept: the body is forwarded undecompressed.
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
fn response_builder(
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> HttpResponseBuilder {
    let mut response = HttpResponse::build(status);
    for (name, value) in headers {
        if SKIP_RESPONSE_HEADERS.contains(&name.as_str()) {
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
    use actix_cloud::actix_web::{
        http::{StatusCode, header},
        web::Bytes,
    };

    use super::{
        MessageUsage, UsageParser, error_chain, messages_url, payload_bytes, response_builder,
        sse_error_event,
    };

    #[test]
    fn forwards_to_the_messages_endpoint() {
        let cases = [
            (
                "https://api.anthropic.com",
                "https://api.anthropic.com/messages",
            ),
            (
                "https://api.anthropic.com/",
                "https://api.anthropic.com/messages",
            ),
            (
                "https://api.anthropic.com/v1",
                "https://api.anthropic.com/v1/messages",
            ),
            (
                "https://api.anthropic.com/v1/",
                "https://api.anthropic.com/v1/messages",
            ),
            (
                "http://localhost:8000/v1",
                "http://localhost:8000/v1/messages",
            ),
        ];
        for (base_url, expected) in cases {
            assert_eq!(messages_url(base_url), expected, "{base_url}");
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
        let usage = MessageUsage::from_message(&value);
        assert_eq!(usage.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.output_tokens, Some(34));
        assert_eq!(usage.cached_tokens, Some(5));
    }

    #[test]
    fn parses_usage_from_stream_events() {
        let mut parser = UsageParser::default();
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

        let usage = parser.into_usage();
        assert_eq!(usage.stop_reason.as_deref(), Some("max_tokens"));
        assert_eq!(usage.input_tokens, Some(7));
        assert_eq!(usage.output_tokens, Some(9));
        assert_eq!(usage.cached_tokens, Some(2));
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

        let response = response_builder(StatusCode::OK, &headers).body(Bytes::new());
        assert!(response.headers().contains_key(header::CONTENT_TYPE));
        assert!(response.headers().contains_key("retry-after"));
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH));
        assert!(!response.headers().contains_key(header::TRANSFER_ENCODING));
    }

    #[test]
    fn renders_an_anthropic_sse_error_event() {
        let event = sse_error_event("boom");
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
}
