//! Shared state for streamed Responses output.
//!
//! Responses streams deliver content both incrementally (`*.delta`) and as
//! snapshots (`*.done`, `content_part.*`, and the terminal `response.output`).
//! Both target transcoders must key delivered content by output index, item id
//! and content index, reconcile snapshots with the streamed prefix, and replay
//! anything the terminal snapshot carries that the incremental events did not.

use std::collections::{HashMap, HashSet};

/// Result of reconciling a snapshot with previously streamed content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Snapshot {
    /// No content was delivered yet; the snapshot was stored and should be
    /// emitted in full.
    Missing,
    /// The snapshot matches the accumulated content; nothing to emit.
    Same,
    /// The snapshot extends the accumulated content; only this suffix is new.
    Suffix(String),
    /// The snapshot disagrees with the accumulated content. The streamed text
    /// is kept and the caller must report the loss.
    Conflict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LateDelta {
    /// The delta extends the text accumulated before any completed snapshot.
    Emitted,
    /// The delta repeats content already covered by a completed snapshot.
    Duplicate,
    /// The delta conflicts with a completed snapshot and was ignored.
    Dropped,
}

#[derive(Default)]
pub(crate) struct ResponsesStreamState {
    text: HashMap<(String, u64, u64), String>,
    text_snapshots: HashSet<(String, u64, u64)>,
    refusal: HashMap<(String, u64, u64), String>,
    refusal_snapshots: HashSet<(String, u64, u64)>,
    reasoning: HashMap<(String, u64), String>,
    logprobs: HashSet<(String, u64, u64)>,
    logprobs_with_bytes: HashSet<(String, u64, u64)>,
    added_items: HashSet<u64>,
    by_output: HashMap<u64, String>,
    by_item: HashMap<String, u64>,
    done_items: HashSet<(u64, String)>,
    message_items: HashSet<u64>,
    multipart: HashSet<(String, u64)>,
    reasoning_items: Vec<(String, u64)>,
    max_output_index: Option<u64>,
}

impl ResponsesStreamState {
    pub(crate) fn push_text(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
        delta: &str,
    ) -> LateDelta {
        let key = (item_id.to_owned(), output_index, content_index);
        if self.text_snapshots.contains(&key) {
            let accumulated = self.text.get(&key).map(String::as_str).unwrap_or_default();
            return if delta.is_empty() || accumulated.ends_with(delta) {
                LateDelta::Duplicate
            } else {
                LateDelta::Dropped
            };
        }
        self.text.entry(key).or_default().push_str(delta);
        LateDelta::Emitted
    }

    pub(crate) fn snapshot_text(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
        snapshot: &str,
    ) -> Snapshot {
        let key = (item_id.to_owned(), output_index, content_index);
        let result = reconcile(self.text.entry(key.clone()), snapshot);
        if !snapshot.is_empty() {
            self.text_snapshots.insert(key);
        }
        result
    }

    pub(crate) fn push_refusal(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
        delta: &str,
    ) -> LateDelta {
        let key = (item_id.to_owned(), output_index, content_index);
        if self.refusal_snapshots.contains(&key) {
            let accumulated = self
                .refusal
                .get(&key)
                .map(String::as_str)
                .unwrap_or_default();
            return if delta.is_empty() || accumulated.ends_with(delta) {
                LateDelta::Duplicate
            } else {
                LateDelta::Dropped
            };
        }
        self.refusal.entry(key).or_default().push_str(delta);
        LateDelta::Emitted
    }

    pub(crate) fn snapshot_refusal(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
        snapshot: &str,
    ) -> Snapshot {
        let key = (item_id.to_owned(), output_index, content_index);
        let result = reconcile(self.refusal.entry(key.clone()), snapshot);
        if !snapshot.is_empty() {
            self.refusal_snapshots.insert(key);
        }
        result
    }

    pub(crate) fn mark_logprobs(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
    ) -> bool {
        self.logprobs
            .insert((item_id.to_owned(), output_index, content_index))
    }

    pub(crate) fn logprobs_delivered(
        &self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
    ) -> bool {
        self.logprobs
            .contains(&(item_id.to_owned(), output_index, content_index))
    }

    pub(crate) fn mark_logprobs_bytes(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
    ) {
        self.logprobs_with_bytes
            .insert((item_id.to_owned(), output_index, content_index));
    }

    pub(crate) fn logprobs_bytes_delivered(
        &self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
    ) -> bool {
        self.logprobs_with_bytes
            .contains(&(item_id.to_owned(), output_index, content_index))
    }

    pub(crate) fn push_reasoning(&mut self, item_id: &str, output_index: u64, delta: &str) {
        self.reasoning
            .entry((item_id.to_owned(), output_index))
            .or_default()
            .push_str(delta);
    }

    pub(crate) fn snapshot_reasoning(
        &mut self,
        item_id: &str,
        output_index: u64,
        snapshot: &str,
    ) -> Snapshot {
        reconcile(
            self.reasoning.entry((item_id.to_owned(), output_index)),
            snapshot,
        )
    }

    /// Record an `output_item.added` event; returns true when it was the first
    /// time the output index was seen.
    pub(crate) fn note_added_item(&mut self, output_index: u64) -> bool {
        self.note_output_index(output_index);
        self.added_items.insert(output_index)
    }

    pub(crate) fn added_item_seen(&self, output_index: u64) -> bool {
        self.added_items.contains(&output_index)
    }

    /// Reconcile an event's output index and item id with the identities seen
    /// so far. Returns the canonical pair plus whether the event disagreed.
    pub(crate) fn resolve_identity(
        &mut self,
        output_index: u64,
        item_id: &str,
    ) -> (u64, String, bool) {
        let mut canonical_index = output_index;
        let mut canonical_id = item_id.to_owned();
        let mut mismatch = false;
        if !item_id.is_empty()
            && let Some(mapped) = self.by_item.get(item_id)
            && *mapped != output_index
        {
            canonical_index = *mapped;
            mismatch = true;
        }
        if let Some(existing) = self.by_output.get(&output_index) {
            if canonical_id.is_empty() {
                canonical_id = existing.clone();
            } else if existing != &canonical_id {
                canonical_id = existing.clone();
                mismatch = true;
            }
        }
        if !canonical_id.is_empty() {
            self.by_output.insert(canonical_index, canonical_id.clone());
            self.by_item.insert(canonical_id.clone(), canonical_index);
        }
        (canonical_index, canonical_id, mismatch)
    }

    /// Record an `output_item.done` event; returns true when it was the first
    /// time the item was completed.
    pub(crate) fn note_done_item(&mut self, output_index: u64, item_id: &str) -> bool {
        self.note_output_index(output_index);
        self.done_items.insert((output_index, item_id.to_owned()))
    }

    pub(crate) fn done_item_seen(&self, output_index: u64, item_id: &str) -> bool {
        self.done_items
            .contains(&(output_index, item_id.to_owned()))
    }

    /// Record a message item; returns true when more than one message item was
    /// seen (their boundaries are lost in the OpenAI targets).
    pub(crate) fn note_message_item(&mut self, output_index: u64) -> bool {
        self.message_items.insert(output_index);
        self.message_items.len() > 1
    }

    /// Record a reasoning item; returns true when it is a later reasoning item
    /// in the same stream.
    pub(crate) fn note_reasoning_item(&mut self, item_id: &str, output_index: u64) -> bool {
        let key = (item_id.to_owned(), output_index);
        if self.reasoning_items.contains(&key) {
            return false;
        }
        self.reasoning_items.push(key);
        self.reasoning_items.len() > 1
    }

    /// Record a content part beyond index 0; returns true the first time a
    /// multi-part message is seen.
    pub(crate) fn note_multipart(
        &mut self,
        item_id: &str,
        output_index: u64,
        content_index: u64,
    ) -> bool {
        content_index > 0 && self.multipart.insert((item_id.to_owned(), output_index))
    }

    pub(crate) fn note_output_index(&mut self, output_index: u64) {
        self.max_output_index = Some(
            self.max_output_index
                .map_or(output_index, |max| max.max(output_index)),
        );
    }

    pub(crate) fn max_output_index(&self) -> Option<u64> {
        self.max_output_index
    }
}

fn reconcile<K: Eq + std::hash::Hash>(
    entry: std::collections::hash_map::Entry<'_, K, String>,
    snapshot: &str,
) -> Snapshot {
    match entry {
        std::collections::hash_map::Entry::Vacant(vacant) => {
            vacant.insert(snapshot.to_owned());
            Snapshot::Missing
        }
        std::collections::hash_map::Entry::Occupied(mut occupied) => {
            let accumulated = occupied.get_mut();
            if accumulated == snapshot {
                Snapshot::Same
            } else if snapshot.starts_with(accumulated.as_str()) {
                let suffix = snapshot[accumulated.len()..].to_owned();
                *accumulated = snapshot.to_owned();
                Snapshot::Suffix(suffix)
            } else {
                Snapshot::Conflict
            }
        }
    }
}
