//! Per-request request/response body capture.
//!
//! When `request.log_data` is enabled, every messages request log gets a
//! writer task. The writer keeps the unflushed body bytes locally and mirrors
//! the valid UTF-8 text to the memory db
//! (`request-log-body:<log_id>:<kind>`) after every event, so the detail
//! endpoint can read the latest in-flight content. When the local buffer
//! reaches `cache.max_request_body_buffer`, or the body ends, the mirror is
//! updated first and the text is then appended to `request_log_bodies`. A
//! buffer of zero flushes every incoming event immediately.
//!
//! The mirror always holds only the unflushed tail, and it is cleared before
//! the corresponding bytes reach the database. This ordering keeps a
//! concurrent detail read from appending bytes that the database already
//! contains. The mirror TTL is the resolved upstream's total timeout; the
//! shared fallback TTL is used before the upstream is known.

use std::{sync::Arc, time::Duration};

use actix_cloud::{
    actix_web::web::Bytes,
    memorydb::MemoryDB,
    tokio::{self, sync::mpsc},
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
    Statement, sea_query::Value,
};

use crate::core::entity::request_log_bodies;

/// Hard upper bound of the configured buffer, to avoid huge allocations when
/// the stored setting predates a configuration change.
pub(crate) const MAX_BODY_BUFFER: usize = 128 * 1024 * 1024;

/// Prefix of unflushed body cache keys.
const CACHE_PREFIX: &str = "request-log-body:";

/// Per-request body logging configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BodyLogConfig {
    /// Flush threshold in bytes; zero flushes every incoming event.
    pub(crate) buffer: usize,
}

impl BodyLogConfig {
    /// Build a config from the stored byte setting.
    pub(crate) fn from_bytes(bytes: u64) -> Self {
        Self {
            buffer: usize::try_from(bytes)
                .unwrap_or(usize::MAX)
                .min(MAX_BODY_BUFFER),
        }
    }
}

/// Cloneable handle used by handlers and the streaming wrapper.
#[derive(Clone)]
pub(crate) struct BodyLogHandle {
    tx: mpsc::Sender<BodyEvent>,
    config: BodyLogConfig,
}

/// One body logging event, processed in order by the writer task.
enum BodyEvent {
    Request(Bytes),
    RequestEnd,
    Response(Bytes),
    Ttl(Duration),
    Finish,
}

impl BodyLogHandle {
    /// Configuration captured when the writer was created.
    pub(crate) fn config(&self) -> BodyLogConfig {
        self.config
    }

    /// Append a piece of the client request body.
    pub(crate) async fn request(&self, body: &Bytes) {
        if !body.is_empty() {
            let _ = self.tx.send(BodyEvent::Request(body.clone())).await;
        }
    }

    /// Mark the end of the request body, flushing its remaining buffer.
    pub(crate) async fn request_end(&self) {
        let _ = self.tx.send(BodyEvent::RequestEnd).await;
    }

    /// Append a piece of the response body.
    pub(crate) async fn response(&self, body: &Bytes) {
        if !body.is_empty() {
            let _ = self.tx.send(BodyEvent::Response(body.clone())).await;
        }
    }

    /// Update the mirror TTL, normally to the upstream total timeout.
    pub(crate) async fn set_ttl(&self, ttl: Duration) {
        let _ = self.tx.send(BodyEvent::Ttl(ttl)).await;
    }

    /// Flush remaining data and stop the writer.
    pub(crate) async fn finish(&self) {
        let _ = self.tx.send(BodyEvent::Finish).await;
    }

    /// Best-effort response append for synchronous stream paths.
    pub(crate) fn try_response(&self, body: &Bytes) {
        if !body.is_empty() {
            let _ = self.tx.try_send(BodyEvent::Response(body.clone()));
        }
    }
}

/// Spawn the body writer for `log_id`.
pub(crate) fn spawn_body_log(
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
    log_id: HyUuid,
    config: BodyLogConfig,
) -> BodyLogHandle {
    let (tx, rx) = mpsc::channel(2);
    tokio::spawn(
        BodyWriter {
            db,
            memorydb,
            log_id,
            ttl: super::DEFAULT_CACHE_TTL,
            buffer: BodyBuffer::new(config.buffer),
            current: None,
            mirror_failed: false,
            failed: false,
        }
        .run(rx),
    );
    BodyLogHandle { tx, config }
}

/// Body column being captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BodyKind {
    Request,
    Response,
}

impl BodyKind {
    fn key_suffix(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
        }
    }
}

pub(crate) fn cache_key(log_id: HyUuid, kind: BodyKind) -> String {
    format!("{CACHE_PREFIX}{log_id}:{}", kind.key_suffix())
}

/// Raw unflushed body bytes of one kind. The trailing incomplete UTF-8
/// character is kept in the buffer until the next chunk or the body end.
#[derive(Debug)]
struct BodyBuffer {
    limit: usize,
    buffer: Vec<u8>,
}

impl BodyBuffer {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            buffer: Vec::new(),
        }
    }

    /// Append `bytes`, returning the text chunks that should be persisted.
    fn append(&mut self, kind: BodyKind, bytes: &[u8]) -> Vec<(BodyKind, String)> {
        let mut out = Vec::new();
        if bytes.is_empty() {
            return out;
        }
        if self.limit == 0 {
            self.append_immediate(kind, bytes, &mut out);
        } else {
            for part in bytes.chunks(self.limit) {
                self.buffer.extend_from_slice(part);
                self.flush_full(kind, &mut out);
            }
        }
        out
    }

    /// Flush everything, including an incomplete UTF-8 tail, lossily.
    fn flush_lossy(&mut self, kind: BodyKind) -> Vec<(BodyKind, String)> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&self.buffer).into_owned();
        self.buffer.clear();
        if text.is_empty() {
            Vec::new()
        } else {
            vec![(kind, text)]
        }
    }

    /// Valid UTF-8 text of the unflushed buffer, for the memory db mirror.
    fn cached_text(&self) -> Option<String> {
        if self.buffer.is_empty() {
            return None;
        }
        let (text, _) = split_text(&self.buffer);
        (!text.is_empty()).then_some(text)
    }

    /// No-buffer mode: append the valid prefix immediately and keep at most
    /// three trailing bytes of an incomplete UTF-8 character.
    fn append_immediate(
        &mut self,
        kind: BodyKind,
        bytes: &[u8],
        out: &mut Vec<(BodyKind, String)>,
    ) {
        let mut combined = Vec::with_capacity(self.buffer.len() + bytes.len());
        combined.append(&mut self.buffer);
        combined.extend_from_slice(bytes);
        let (text, carry) = split_text(&combined);
        self.buffer = carry;
        if !text.is_empty() {
            out.push((kind, text));
        }
    }

    /// Flush complete pieces while the buffer has reached the threshold.
    fn flush_full(&mut self, kind: BodyKind, out: &mut Vec<(BodyKind, String)>) {
        while self.buffer.len() >= self.limit {
            let Some((split, text)) = split_utf8(&self.buffer, self.limit) else {
                break;
            };
            self.buffer.drain(..split);
            if !text.is_empty() {
                out.push((kind, text));
            }
        }
    }
}

/// Split `buffer` at a UTF-8 boundary at or after `limit`.
///
/// Returns the split index and the valid text before it. `None` means the
/// buffer only contains an incomplete trailing character; wait for more data.
fn split_utf8(buffer: &[u8], limit: usize) -> Option<(usize, String)> {
    if buffer.is_empty() || limit == 0 {
        return None;
    }
    match std::str::from_utf8(buffer) {
        Ok(text) => {
            let mut split = limit.min(text.len());
            while split > 0 && !text.is_char_boundary(split) {
                split -= 1;
            }
            if split == 0 {
                // The first character is longer than the threshold; flush it
                // whole to guarantee progress.
                split = text
                    .chars()
                    .next()
                    .map(|ch| ch.len_utf8())
                    .unwrap_or(text.len());
            }
            Some((split, text[..split].to_owned()))
        }
        Err(err) => {
            let valid = err.valid_up_to();
            if valid > 0 {
                let text = std::str::from_utf8(&buffer[..valid])
                    .expect("valid prefix")
                    .to_owned();
                Some((valid, text))
            } else if err.error_len().is_none() {
                None
            } else {
                // Invalid bytes at the start: replace them and make progress.
                let take = limit.min(buffer.len()).max(1);
                Some((take, String::from_utf8_lossy(&buffer[..take]).into_owned()))
            }
        }
    }
}

/// Split a raw buffer into cacheable UTF-8 text and an incomplete trailing
/// character (at most three bytes).
fn split_text(bytes: &[u8]) -> (String, Vec<u8>) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), Vec::new()),
        Err(err) => {
            let valid = err.valid_up_to();
            if err.error_len().is_none() {
                let text = std::str::from_utf8(&bytes[..valid])
                    .expect("valid prefix")
                    .to_owned();
                (text, bytes[valid..].to_vec())
            } else {
                // Invalid bytes in the middle are replaced; the database TEXT
                // column would replace them at flush time as well.
                (String::from_utf8_lossy(bytes).into_owned(), Vec::new())
            }
        }
    }
}

/// Writer task: serializes all appends of one request log.
struct BodyWriter {
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
    log_id: HyUuid,
    ttl: Duration,
    /// Local unflushed body bytes; the source of truth for the writer.
    buffer: BodyBuffer,
    /// Current body kind, if the local buffer is non-empty.
    current: Option<BodyKind>,
    /// Stop writing the memory db mirror after a cache failure.
    mirror_failed: bool,
    failed: bool,
}

impl BodyWriter {
    async fn run(mut self, mut rx: mpsc::Receiver<BodyEvent>) {
        while let Some(event) = rx.recv().await {
            if self.failed {
                return;
            }
            match event {
                BodyEvent::Request(bytes) => self.append(BodyKind::Request, &bytes).await,
                BodyEvent::RequestEnd => self.end(BodyKind::Request).await,
                BodyEvent::Response(bytes) => self.append(BodyKind::Response, &bytes).await,
                BodyEvent::Ttl(ttl) => self.ttl = ttl,
                BodyEvent::Finish => {
                    self.finish().await;
                    return;
                }
            }
        }
        // All handles were dropped without an explicit finish.
        self.finish().await;
    }

    async fn append(&mut self, kind: BodyKind, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if self.current != Some(kind) {
            self.flush_current().await;
            self.current = Some(kind);
        }
        let chunks = self.buffer.append(kind, bytes);
        // Update the mirror before the database write. The mirror then only
        // exposes bytes that are not in the database yet, so a concurrent
        // detail read cannot append already-persisted bytes twice.
        self.mirror().await;
        self.write(chunks).await;
    }

    async fn flush_current(&mut self) {
        if let Some(kind) = self.current {
            self.end(kind).await;
        }
    }

    async fn end(&mut self, kind: BodyKind) {
        if self.current != Some(kind) {
            return;
        }
        let chunks = self.buffer.flush_lossy(kind);
        // Clear the mirror before appending the same bytes to the database.
        self.delete_mirror(kind).await;
        self.write(chunks).await;
        self.current = None;
    }

    async fn finish(&mut self) {
        if self.failed {
            return;
        }
        self.flush_current().await;
    }

    /// Write the unflushed valid text to the memory db cache.
    async fn mirror(&mut self) {
        if self.mirror_failed || self.failed {
            return;
        }
        let Some(kind) = self.current else {
            return;
        };
        let Some(text) = self.buffer.cached_text() else {
            self.delete_mirror(kind).await;
            return;
        };
        let key = cache_key(self.log_id, kind);
        if let Err(err) = self.memorydb.set_ex(&key, &text, &self.ttl).await {
            warn!(
                id = %self.log_id,
                kind = ?kind,
                error = %err,
                "failed to write body cache, stopping cache mirroring"
            );
            self.mirror_failed = true;
            // A failed write may leave an older value behind; drop it so the
            // detail view does not append stale bytes.
            let _ = self.memorydb.del(&key).await;
        }
    }

    async fn delete_mirror(&mut self, kind: BodyKind) {
        let key = cache_key(self.log_id, kind);
        if let Err(err) = self.memorydb.del(&key).await {
            warn!(
                id = %self.log_id,
                kind = ?kind,
                error = %err,
                "failed to clear body cache"
            );
            self.mirror_failed = true;
        }
    }

    async fn write(&mut self, chunks: Vec<(BodyKind, String)>) {
        for (kind, text) in chunks {
            let text = sanitize(text);
            if text.is_empty() {
                continue;
            }
            if let Err(err) = RequestLogBodyRepo::append(&self.db, self.log_id, kind, text).await {
                warn!(
                    id = %self.log_id,
                    kind = ?kind,
                    error = %err,
                    "failed to append request log body, stopping body capture"
                );
                self.failed = true;
                // The database and the mirror have diverged: drop the mirror
                // so the detail view shows the persisted prefix instead of a
                // partial body with a hole.
                self.delete_mirror(kind).await;
                return;
            }
        }
    }
}

/// PostgreSQL TEXT cannot store NUL; replace it only when present.
fn sanitize(mut text: String) -> String {
    if text.contains('\0') {
        text = text.replace('\0', "\u{FFFD}");
    }
    text
}

/// Append/read helpers for `request_log_bodies`.
pub(crate) struct RequestLogBodyRepo;

impl RequestLogBodyRepo {
    pub(crate) async fn append<C>(
        db: &C,
        log_id: HyUuid,
        kind: BodyKind,
        text: String,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let sql = match kind {
            BodyKind::Request => APPEND_REQUEST,
            BodyKind::Response => APPEND_RESPONSE,
        };
        let values: Vec<Value> = vec![
            Value::from(HyUuid::new()),
            Value::from(log_id),
            Value::from(text),
        ];
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql, values);
        db.execute_raw(stmt).await?;
        Ok(())
    }

    /// Read the persisted body row of `log_id`.
    pub(crate) async fn find<C>(db: &C, log_id: HyUuid) -> Result<Option<request_log_bodies::Model>>
    where
        C: ConnectionTrait,
    {
        Ok(request_log_bodies::Entity::find()
            .filter(request_log_bodies::Column::RequestLogId.eq(log_id))
            .one(db)
            .await?)
    }

    /// Read the unflushed body cache of `log_id`, if any.
    pub(crate) async fn cached_body(
        memorydb: &Arc<dyn MemoryDB>,
        log_id: HyUuid,
        kind: BodyKind,
    ) -> Option<String> {
        let key = cache_key(log_id, kind);
        match memorydb.get(&key).await {
            Ok(value) => value,
            Err(err) => {
                warn!(
                    id = %log_id,
                    kind = ?kind,
                    error = %err,
                    "failed to read cached request log body"
                );
                None
            }
        }
    }
}

const APPEND_REQUEST: &str = r#"
INSERT INTO "request_log_bodies"
    ("id", "request_log_id", "request_body", "created_at", "updated_at")
VALUES ($1, $2, $3, now(), now())
ON CONFLICT ("request_log_id") DO UPDATE
SET "request_body" = COALESCE("request_log_bodies"."request_body", '') || EXCLUDED."request_body",
    "updated_at" = now()
"#;

const APPEND_RESPONSE: &str = r#"
INSERT INTO "request_log_bodies"
    ("id", "request_log_id", "response_body", "created_at", "updated_at")
VALUES ($1, $2, $3, now(), now())
ON CONFLICT ("request_log_id") DO UPDATE
SET "response_body" = COALESCE("request_log_bodies"."response_body", '') || EXCLUDED."response_body",
    "updated_at" = now()
"#;

#[cfg(test)]
mod tests {
    use sea_orm::{DbBackend, MockDatabase, MockExecResult};

    use super::*;

    #[test]
    fn zero_limit_flushes_every_event() {
        let mut buffer = BodyBuffer::new(0);
        assert_eq!(
            buffer.append(BodyKind::Request, b"abc"),
            vec![(BodyKind::Request, "abc".to_owned())]
        );
        assert_eq!(
            buffer.append(BodyKind::Request, "你好".as_bytes()),
            vec![(BodyKind::Request, "你好".to_owned())]
        );
    }

    #[test]
    fn zero_limit_keeps_incomplete_utf8_carry() {
        let mut buffer = BodyBuffer::new(0);
        let bytes = "你".as_bytes();
        assert!(buffer.append(BodyKind::Request, &bytes[..2]).is_empty());
        assert_eq!(
            buffer.append(BodyKind::Request, &bytes[2..]),
            vec![(BodyKind::Request, "你".to_owned())]
        );
    }

    #[test]
    fn flushes_at_threshold_and_keeps_remainder() {
        let mut buffer = BodyBuffer::new(4);
        assert_eq!(
            buffer.append(BodyKind::Request, b"abcdef"),
            vec![(BodyKind::Request, "abcd".to_owned())]
        );
        assert_eq!(
            buffer.flush_lossy(BodyKind::Request),
            vec![(BodyKind::Request, "ef".to_owned())]
        );
    }

    #[test]
    fn flushes_threshold_with_utf8_boundary() {
        let mut buffer = BodyBuffer::new(2);
        assert_eq!(
            buffer.append(BodyKind::Request, "你a".as_bytes()),
            vec![(BodyKind::Request, "你".to_owned())]
        );
        assert_eq!(
            buffer.flush_lossy(BodyKind::Request),
            vec![(BodyKind::Request, "a".to_owned())]
        );
    }

    #[test]
    fn request_end_switches_to_response() {
        let mut buffer = BodyBuffer::new(8);
        assert!(buffer.append(BodyKind::Request, b"req").is_empty());
        assert_eq!(
            buffer.flush_lossy(BodyKind::Request),
            vec![(BodyKind::Request, "req".to_owned())]
        );
        assert!(buffer.append(BodyKind::Response, b"rsp").is_empty());
        assert_eq!(
            buffer.flush_lossy(BodyKind::Response),
            vec![(BodyKind::Response, "rsp".to_owned())]
        );
    }

    #[test]
    fn invalid_bytes_are_replaced() {
        let mut buffer = BodyBuffer::new(0);
        assert_eq!(
            buffer.append(BodyKind::Response, b"a\xFFb"),
            vec![(BodyKind::Response, "a\u{FFFD}b".to_owned())]
        );
    }

    #[test]
    fn finish_flushes_incomplete_tail_lossily() {
        let mut buffer = BodyBuffer::new(8);
        let bytes = "你".as_bytes();
        assert!(buffer.append(BodyKind::Response, &bytes[..2]).is_empty());
        assert_eq!(
            buffer.flush_lossy(BodyKind::Response),
            vec![(BodyKind::Response, "\u{FFFD}".to_owned())]
        );
    }

    #[test]
    fn cached_text_keeps_incomplete_tail_out() {
        let mut buffer = BodyBuffer::new(8);
        let bytes = "a你".as_bytes();
        assert!(buffer.append(BodyKind::Request, &bytes[..2]).is_empty());
        assert_eq!(buffer.cached_text().as_deref(), Some("a"));
        assert!(buffer.append(BodyKind::Request, &bytes[2..]).is_empty());
        assert_eq!(buffer.cached_text().as_deref(), Some("a你"));
    }

    #[test]
    fn cache_keys_are_scoped() {
        let id = HyUuid::new();
        assert_ne!(
            cache_key(id, BodyKind::Request),
            cache_key(id, BodyKind::Response)
        );
        assert!(cache_key(id, BodyKind::Request).starts_with(CACHE_PREFIX));
    }

    #[test]
    fn split_text_keeps_incomplete_tail() {
        let bytes = "你".as_bytes();
        let (text, carry) = split_text(&bytes[..2]);
        assert!(text.is_empty());
        assert_eq!(carry, bytes[..2]);

        let combined = [b"a".as_slice(), &bytes[..2]].concat();
        let (text, carry) = split_text(&combined);
        assert_eq!(text, "a");
        assert_eq!(carry, bytes[..2]);
    }

    #[test]
    fn split_text_replaces_invalid_bytes() {
        let (text, carry) = split_text(b"a\xFFb");
        assert_eq!(text, "a\u{FFFD}b");
        assert!(carry.is_empty());
    }

    #[test]
    fn sanitize_replaces_nul() {
        assert_eq!(sanitize("a\0b".to_owned()), "a\u{FFFD}b");
        assert_eq!(sanitize("ab".to_owned()), "ab");
    }

    #[actix_cloud::tokio::test]
    async fn append_request_uses_request_column_only() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .into_connection();
        RequestLogBodyRepo::append(&db, HyUuid::new(), BodyKind::Request, "hello".to_owned())
            .await
            .unwrap();
        let log = db.into_transaction_log();
        assert_eq!(log.len(), 1);
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains(r#"INSERT INTO "request_log_bodies""#), "{sql}");
        assert!(sql.contains(r#"ON CONFLICT ("request_log_id")"#), "{sql}");
        assert!(sql.contains(r#""request_body" = COALESCE"#), "{sql}");
        assert!(!sql.contains("response_body"), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn append_response_uses_response_column_only() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .into_connection();
        RequestLogBodyRepo::append(&db, HyUuid::new(), BodyKind::Response, "hello".to_owned())
            .await
            .unwrap();
        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains(r#"ON CONFLICT ("request_log_id")"#), "{sql}");
        assert!(sql.contains(r#""response_body" = COALESCE"#), "{sql}");
        assert!(!sql.contains("request_body"), "{sql}");
    }
}
