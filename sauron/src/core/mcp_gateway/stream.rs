use std::{
    collections::{BTreeSet, VecDeque},
    pin::Pin,
    task::{Context, Poll},
};

use actix_cloud::actix_web::web::Bytes;
use futures_util::Stream;
use serde_json::Value;

use super::{health::LastErrorRecorder, log::ToolCallLog};
use crate::core::gateway::{error_chain, take_complete_events};

/// Response body type of an upstream MCP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContentKind {
    Json,
    Sse,
    Other,
}

pub(super) fn content_kind(headers: &reqwest::header::HeaderMap) -> ContentKind {
    let Some(value) = headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return ContentKind::Other;
    };
    let mime = value.split(';').next().unwrap_or_default().trim();
    if mime.eq_ignore_ascii_case("text/event-stream") {
        ContentKind::Sse
    } else if mime.eq_ignore_ascii_case("application/json") || mime.ends_with("+json") {
        ContentKind::Json
    } else {
        ContentKind::Other
    }
}

/// Keep only tools authorized for the calling virtual key from a
/// `tools/list` result; returns whether the value changed.
pub(super) fn filter_authorized_tools(value: &mut Value, authorized: &BTreeSet<String>) -> bool {
    let Some(tools) = value
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let before = tools.len();
    tools.retain(|tool| {
        tool.get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| authorized.contains(name))
    });
    tools.len() != before
}

/// How a streamed response is transformed.
pub(super) enum StreamMode {
    PassThrough,
    Sse {
        /// Tools authorized for the calling virtual key.
        authorized: Option<BTreeSet<String>>,
    },
}

/// Streams an upstream body, rewriting SSE events and logging the tool call
/// when the stream ends or is dropped.
pub(super) struct ResponseStream<S> {
    inner: Pin<Box<S>>,
    mode: StreamMode,
    buffer: Vec<u8>,
    pending: VecDeque<Bytes>,
    stream_error: Option<reqwest::Error>,
    upstream_done: bool,
    done: bool,
    log: Option<ToolCallLog>,
    health: Option<LastErrorRecorder>,
}

impl<S> ResponseStream<S> {
    pub(super) fn new(
        inner: S,
        mode: StreamMode,
        log: Option<ToolCallLog>,
        health: LastErrorRecorder,
    ) -> Self {
        Self {
            inner: Box::pin(inner),
            mode,
            buffer: Vec::new(),
            pending: VecDeque::new(),
            stream_error: None,
            upstream_done: false,
            done: false,
            log,
            health: Some(health),
        }
    }

    /// Feed a chunk through the SSE transformer, queueing complete events.
    fn feed(&mut self, chunk: &[u8]) {
        let Self {
            buffer,
            mode,
            pending,
            log,
            ..
        } = self;
        let StreamMode::Sse { authorized } = mode else {
            return;
        };
        buffer.extend_from_slice(chunk);
        let mut output = Vec::new();
        take_complete_events(buffer, |event| {
            match rewrite_event(event, authorized.as_ref(), log) {
                Some(rewritten) => output.extend_from_slice(&rewritten),
                None => output.extend_from_slice(event),
            }
        });
        if !output.is_empty() {
            pending.push_back(Bytes::from(output));
        }
    }

    /// Flush the trailing partial event when the upstream stream ends.
    fn finish_upstream(&mut self) {
        let rest = std::mem::take(&mut self.buffer);
        if rest.is_empty() {
            return;
        }
        let Self {
            mode, pending, log, ..
        } = self;
        let StreamMode::Sse { authorized } = mode else {
            pending.push_back(Bytes::from(rest));
            return;
        };
        match rewrite_event(&rest, authorized.as_ref(), log) {
            Some(rewritten) => pending.push_back(Bytes::from(rewritten)),
            None => pending.push_back(Bytes::from(rest)),
        }
    }

    fn finish_log(&mut self) {
        drop(self.log.take());
    }

    /// Clear the upstream's previous forwarding error.
    fn record_success(&mut self) {
        if let Some(mut health) = self.health.take() {
            health.success();
        }
    }
}

impl<S> Stream for ResponseStream<S>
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
            this.done = true;
            let error = this.stream_error.take();
            this.finish_log();
            return match error {
                Some(err) => Poll::Ready(Some(Err(err))),
                None => Poll::Ready(None),
            };
        }
        loop {
            match this.inner.as_mut().poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if matches!(this.mode, StreamMode::PassThrough) {
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    this.feed(&chunk);
                    if let Some(chunk) = this.pending.pop_front() {
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                }
                Poll::Ready(Some(Err(err))) => {
                    if let Some(log) = &mut this.log {
                        log.set_error(error_chain(&err));
                    }
                    if let Some(mut health) = this.health.take() {
                        health.error(error_chain(&err));
                    }
                    this.finish_upstream();
                    this.stream_error = Some(err);
                    this.upstream_done = true;
                    if let Some(chunk) = this.pending.pop_front() {
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    this.done = true;
                    this.finish_log();
                    return Poll::Ready(Some(Err(this
                        .stream_error
                        .take()
                        .expect("stream error is set"))));
                }
                Poll::Ready(None) => {
                    this.record_success();
                    this.finish_upstream();
                    this.upstream_done = true;
                    if let Some(chunk) = this.pending.pop_front() {
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    this.done = true;
                    this.finish_log();
                    return Poll::Ready(None);
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl<S> Drop for ResponseStream<S> {
    fn drop(&mut self) {
        if !self.done && !self.upstream_done {
            if let Some(log) = &mut self.log {
                log.mark_client_disconnect();
            }
            // The upstream forward itself succeeded, so clear its previous
            // error like a normally completed response.
            self.record_success();
        }
        self.finish_log();
    }
}

/// Rewrite one complete SSE event, observing its JSON-RPC data. Returns the
/// new event only when a `tools/list` result changed.
fn rewrite_event(
    event: &[u8],
    authorized: Option<&BTreeSet<String>>,
    log: &mut Option<ToolCallLog>,
) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(event).ok()?;
    let mut data = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("data:")
            && data.replace(value.trim_start()).is_some()
        {
            // More than one data line: leave the event untouched.
            return None;
        }
    }
    let data = data?;
    let mut value: Value = serde_json::from_str(data).ok()?;
    let changed =
        authorized.is_some_and(|authorized| filter_authorized_tools(&mut value, authorized));
    if let Some(log) = log {
        log.observe(&value);
    }
    if !changed {
        return None;
    }
    let data = serde_json::to_string(&value).ok()?;
    let mut output = String::with_capacity(event.len());
    for line in text.lines() {
        if line.strip_prefix("data:").is_some() {
            output.push_str("data: ");
            output.push_str(&data);
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    output.push('\n');
    Some(output.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorized(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn identifies_response_content_types() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(content_kind(&headers), ContentKind::Other);

        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "text/event-stream; charset=utf-8".parse().unwrap(),
        );
        assert_eq!(content_kind(&headers), ContentKind::Sse);

        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "application/json".parse().unwrap(),
        );
        assert_eq!(content_kind(&headers), ContentKind::Json);

        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "application/problem+json".parse().unwrap(),
        );
        assert_eq!(content_kind(&headers), ContentKind::Json);

        headers.insert(reqwest::header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert_eq!(content_kind(&headers), ContentKind::Other);
    }

    #[test]
    fn keeps_only_authorized_tools() {
        let mut value = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "tools": [
                    {"name": "read_file"},
                    {"name": "write_file"},
                ]
            }
        });
        assert!(filter_authorized_tools(
            &mut value,
            &authorized(&["read_file"])
        ));
        assert_eq!(value["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(value["result"]["tools"][0]["name"], "read_file");

        assert!(!filter_authorized_tools(
            &mut value,
            &authorized(&["read_file"])
        ));
    }

    #[test]
    fn an_empty_authorization_hides_every_tool() {
        let mut value = serde_json::json!({
            "result": {"tools": [{"name": "read_file"}]}
        });
        assert!(filter_authorized_tools(&mut value, &authorized(&[])));
        assert!(value["result"]["tools"].as_array().unwrap().is_empty());
    }

    #[test]
    fn ignores_values_without_a_tool_list() {
        let mut value = serde_json::json!({"result": {"content": []}});
        assert!(!filter_authorized_tools(
            &mut value,
            &authorized(&["read_file"])
        ));
    }

    #[test]
    fn rewrites_events_and_keeps_extra_fields() {
        let event = b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\
                      \"result\":{\"tools\":[{\"name\":\"a\"},{\"name\":\"b\"}]}}\n\n";
        let rewritten = rewrite_event(event, Some(&authorized(&["a"])), &mut None).unwrap();
        let text = std::str::from_utf8(&rewritten).unwrap();
        assert!(text.contains("event: message"), "{text}");
        assert!(text.contains(r#""name":"a""#), "{text}");
        assert!(!text.contains(r#""name":"b""#), "{text}");
        assert!(text.ends_with("\n\n"), "{text}");
    }

    #[test]
    fn leaves_unchanged_events_alone() {
        let event = b"data: {\"jsonrpc\":\"2.0\",\"id\":1,\
                      \"result\":{\"tools\":[{\"name\":\"a\"}]}}\n\n";
        assert!(rewrite_event(event, Some(&authorized(&["a", "b"])), &mut None).is_none());
        assert!(rewrite_event(event, None, &mut None).is_none());

        let event = b"data: not-json\n\n";
        assert!(rewrite_event(event, Some(&authorized(&["a"])), &mut None).is_none());

        let multi = b"data: {}\ndata: {}\n\n";
        assert!(rewrite_event(multi, Some(&authorized(&["a"])), &mut None).is_none());
    }
}
