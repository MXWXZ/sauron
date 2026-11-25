use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Why a piece of source information could not be preserved exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossKind {
    /// The source field or construct has no representation in the target format.
    Dropped,
    /// The value was translated, but its semantics or limits differ in the target.
    Approximated,
    /// The target requires a value the source did not provide; a default was inserted.
    Synthesized,
    /// The source value was invalid for the target and had to be replaced or removed.
    Invalid,
    /// The source ordering could not be preserved in the target.
    Reordered,
}

/// A single unavoidable information loss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Loss {
    /// Source location (or the target field for synthesized values), as a JSON
    /// Pointer (RFC 6901) such as `/messages/0/content/1/image_url/detail`.
    pub path: String,
    /// Category of the loss.
    pub kind: LossKind,
    /// Human-readable explanation.
    pub description: String,
    /// Original value, when it is small enough to be useful in logs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// Maximum serialized size of a value retained in a [`Loss`].
const MAX_LOSS_VALUE_BYTES: usize = 1024;
/// Maximum length of a string retained in a [`Loss`].
const MAX_LOSS_STRING_BYTES: usize = 256;

#[derive(Debug, Default)]
pub(crate) struct LossCollector {
    losses: Vec<Loss>,
    seen: HashSet<(String, LossKind, String)>,
}

impl LossCollector {
    pub(crate) fn record(
        &mut self,
        path: impl Into<String>,
        kind: LossKind,
        description: impl Into<String>,
        value: Option<&Value>,
    ) {
        let path = path.into();
        let description = description.into();
        let key = (path.clone(), kind, description.clone());
        if !self.seen.insert(key) {
            return;
        }
        self.losses.push(Loss {
            path,
            kind,
            description,
            value: value.and_then(small_value),
        });
    }

    pub(crate) fn dropped(
        &mut self,
        path: impl Into<String>,
        description: impl Into<String>,
        value: Option<&Value>,
    ) {
        self.record(path, LossKind::Dropped, description, value);
    }

    pub(crate) fn approximated(
        &mut self,
        path: impl Into<String>,
        description: impl Into<String>,
        value: Option<&Value>,
    ) {
        self.record(path, LossKind::Approximated, description, value);
    }

    pub(crate) fn synthesized(
        &mut self,
        path: impl Into<String>,
        description: impl Into<String>,
        value: Option<&Value>,
    ) {
        self.record(path, LossKind::Synthesized, description, value);
    }

    pub(crate) fn invalid(
        &mut self,
        path: impl Into<String>,
        description: impl Into<String>,
        value: Option<&Value>,
    ) {
        self.record(path, LossKind::Invalid, description, value);
    }

    pub(crate) fn reordered(&mut self, path: impl Into<String>, description: impl Into<String>) {
        self.record(path, LossKind::Reordered, description, None);
    }

    pub(crate) fn as_slice(&self) -> &[Loss] {
        &self.losses
    }

    pub(crate) fn take(&mut self) -> Vec<Loss> {
        self.seen.clear();
        std::mem::take(&mut self.losses)
    }

    pub(crate) fn merge(&mut self, other: Vec<Loss>) {
        for loss in other {
            let key = (loss.path.clone(), loss.kind, loss.description.clone());
            if self.seen.insert(key) {
                self.losses.push(loss);
            }
        }
    }
}

fn small_value(value: &Value) -> Option<Value> {
    match value {
        Value::String(s) if s.len() > MAX_LOSS_STRING_BYTES => return None,
        Value::Array(items) if items.len() > 16 => return None,
        Value::Object(map) if map.len() > 16 => return None,
        _ => {}
    }
    let size = serde_json::to_vec(value).ok()?.len();
    (size <= MAX_LOSS_VALUE_BYTES).then(|| value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_identical_losses() {
        let mut collector = LossCollector::default();
        collector.dropped("/x", "same", None);
        collector.dropped("/x", "same", None);
        collector.dropped("/x", "different", None);
        assert_eq!(collector.as_slice().len(), 2);
    }

    #[test]
    fn keeps_small_values_and_omits_large_ones() {
        let mut collector = LossCollector::default();
        collector.dropped("/small", "small", Some(&Value::String("ok".into())));
        collector.dropped(
            "/large",
            "large",
            Some(&Value::String("x".repeat(MAX_LOSS_STRING_BYTES + 1))),
        );
        assert_eq!(
            collector.as_slice()[0].value,
            Some(Value::String("ok".into()))
        );
        assert!(collector.as_slice()[1].value.is_none());
    }

    #[test]
    fn merge_preserves_deduplication() {
        let mut first = LossCollector::default();
        first.dropped("/x", "same", None);
        let mut second = LossCollector::default();
        second.dropped("/x", "same", None);
        second.dropped("/y", "other", None);
        let second = second.take();
        first.merge(second);
        assert_eq!(first.as_slice().len(), 2);
    }
}
