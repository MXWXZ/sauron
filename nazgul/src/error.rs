use crate::{Direction, Format, Loss};

/// Errors produced while parsing or converting a body.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The body was not valid JSON for the declared source format.
    #[error("invalid JSON in {direction} body for {format}: {source}")]
    Json {
        direction: Direction,
        format: Format,
        #[source]
        source: serde_json::Error,
    },
    /// The body was valid JSON but did not match the protocol schema.
    #[error("invalid {direction} body for {format}: {message}")]
    InvalidBody {
        direction: Direction,
        format: Format,
        message: String,
    },
    /// An incrementally fed SSE stream was malformed.
    #[error("invalid SSE stream: {0}")]
    InvalidSse(String),
    /// The requested conversion is not implemented.
    #[error("unsupported conversion from {from} to {to} ({direction}): {reason}")]
    Unsupported {
        direction: Direction,
        from: Format,
        to: Format,
        reason: String,
    },
    /// Strict mode rejected a conversion because it was lossy.
    #[error("lossy conversion rejected in strict mode ({count} losses)", count = .losses.len())]
    Lossy { losses: Vec<Loss> },
}
