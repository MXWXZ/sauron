use bytes::Bytes;
use serde_json::Value;
use sse_core::{SseDecoder as CoreDecoder, SseEvent as CoreEvent};

use crate::Error;

/// A single dispatched server-sent event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SseEvent {
    /// `None` when the frame carried no `event:` field.
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

/// Maximum size of one accumulated SSE event. LLM tool arguments can be large.
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

/// Incremental SSE decoder backed by the `sse-core` state machine.
#[derive(Debug)]
pub(crate) struct SseDecoder {
    decoder: CoreDecoder,
    finished: bool,
}

impl Default for SseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SseDecoder {
    pub(crate) fn new() -> Self {
        let limit = std::num::NonZeroUsize::new(MAX_EVENT_BYTES).expect("non-zero limit");
        Self {
            decoder: CoreDecoder::with_limit(limit),
            finished: false,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, Error> {
        if self.finished {
            return Err(Error::InvalidSse("push() called after finish()".into()));
        }
        let mut buf = Bytes::copy_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(event) = self.decoder.next(&mut buf) {
            match event {
                Ok(CoreEvent::Message(message)) => events.push(SseEvent {
                    event: (message.event != "message").then(|| message.event.into_owned()),
                    data: message.data,
                    id: message.last_event_id.map(|id| id.to_string()),
                }),
                // Retry hints are transport-level reconnection data, not payload.
                Ok(CoreEvent::Retry(_)) => {}
                Err(error) => return Err(Error::InvalidSse(error.to_string())),
            }
        }
        Ok(events)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<SseEvent>, Error> {
        if self.finished {
            return Ok(Vec::new());
        }
        // Some upstreams omit the blank line that terminates the last event.
        let events = self.push(b"\n\n")?;
        self.finished = true;
        Ok(events)
    }
}

pub(crate) fn event_frame(event: &str, data: &str) -> String {
    let mut out = String::with_capacity(event.len() + data.len() + 16);
    out.push_str("event: ");
    out.push_str(event);
    out.push('\n');
    push_data_field(&mut out, data);
    out.push('\n');
    out
}

pub(crate) fn data_frame(data: &str) -> String {
    let mut out = String::with_capacity(data.len() + 8);
    push_data_field(&mut out, data);
    out.push('\n');
    out
}

/// Attach a stream `obfuscation` padding string to the first JSON data frame
/// produced from one source chunk. Both OpenAI protocols document this field on
/// their streaming delta events.
pub(crate) fn attach_obfuscation(output: String, obfuscation: &Value) -> String {
    let mut lines: Vec<String> = output.split('\n').map(str::to_owned).collect();
    for line in &mut lines {
        let Some(json) = line.strip_prefix("data: ") else {
            continue;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(json) else {
            break;
        };
        let Some(map) = value.as_object_mut() else {
            break;
        };
        map.insert("obfuscation".into(), obfuscation.clone());
        if let Ok(rendered) = serde_json::to_string(&value) {
            *line = format!("data: {rendered}");
        }
        break;
    }
    lines.join("\n")
}

fn push_data_field(out: &mut String, data: &str) {
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(decoder.push(chunk).unwrap());
        }
        events.extend(decoder.finish().unwrap());
        events
    }

    #[test]
    fn parses_openai_frames() {
        let events = collect(&[b"data: {\"a\":1}\n", b"\ndata: [DONE]\n\n"]);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, None);
        assert_eq!(events[0].data, "{\"a\":1}");
        assert_eq!(events[1].data, "[DONE]");
    }

    #[test]
    fn parses_anthropic_frames_and_comments() {
        let events = collect(&[
            b": ping\n\n",
            b"event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
        ]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message_start"));
        assert_eq!(events[0].data, "{\"type\":\"message_start\"}");
    }

    #[test]
    fn handles_all_line_endings_and_multiline_data() {
        for line_ending in ["\n", "\r", "\r\n"] {
            let input = format!(
                "event: x{le}data: line1{le}data: line2{le}{le}",
                le = line_ending
            );
            let events = collect(&[input.as_bytes()]);
            assert_eq!(events.len(), 1, "line ending {line_ending:?}");
            assert_eq!(events[0].data, "line1\nline2");
        }
    }

    #[test]
    fn is_invariant_under_arbitrary_chunk_splits() {
        let input = b": comment\n\nevent: message_start\ndata: {\"type\":\"message_start\"}\n\ndata: [DONE]\n\n";
        let expected = collect(&[input]);
        for split in 0..=input.len() {
            let got = collect(&[&input[..split], &input[split..]]);
            assert_eq!(got, expected, "split at {split}");
        }
        let byte_chunks: Vec<&[u8]> = input.chunks(1).collect();
        assert_eq!(collect(&byte_chunks), expected);
    }

    #[test]
    fn accepts_missing_trailing_blank_line() {
        let events = collect(&[b"event: x\ndata: 1"]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("x"));
        assert_eq!(events[0].data, "1");
    }

    #[test]
    fn ignores_comments_and_empty_events() {
        let events = collect(&[b": keepalive\n\nevent: ping\n\n"]);
        assert!(events.is_empty());
    }

    #[test]
    fn writes_canonical_frames() {
        assert_eq!(data_frame("[DONE]"), "data: [DONE]\n\n");
        assert_eq!(
            event_frame("ping", "{\"type\":\"ping\"}"),
            "event: ping\ndata: {\"type\":\"ping\"}\n\n"
        );
    }

    #[test]
    fn exposes_last_event_id_and_ignores_retry() {
        let events = collect(&[b"id: 7\nretry: 1000\ndata: x\n\n"]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id.as_deref(), Some("7"));
        assert_eq!(events[0].data, "x");
    }

    #[test]
    fn strips_utf8_bom() {
        let events = collect(&[b"\xef\xbb\xbfdata: x\n\n"]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "x");
    }

    #[test]
    fn accepts_values_without_leading_space() {
        let events = collect(&[b"event:custom\ndata:{\"a\":1}\n\n"]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("custom"));
        assert_eq!(events[0].data, "{\"a\":1}");
    }

    #[test]
    fn empty_stream_yields_nothing() {
        assert!(collect(&[]).is_empty());
        assert!(collect(&[b": keepalive\n\n"]).is_empty());
    }
}
