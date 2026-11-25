//! Protocol-neutral intermediate representation.
//!
//! The IR is a superset of the constructs exposed by the supported endpoints. A
//! value that a source protocol can express but the target cannot is represented
//! here (when possible) and reported as a [`crate::Loss`] when rendered.

use std::collections::BTreeMap;

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Assistant,
    System,
    Developer,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Request {
    pub model: String,
    pub system: Vec<TextBlock>,
    pub messages: Vec<Message>,
    pub tools: Vec<Tool>,
    pub tool_choice: Option<ToolChoice>,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u64>,
    pub stop_sequences: Vec<String>,
    pub stream: bool,
    /// Stable user identifier (`user` in the OpenAI protocols,
    /// `metadata.user_id` in Anthropic Messages).
    pub metadata_user_id: Option<String>,
    /// Additional OpenAI `metadata` entries, keyed by name. `user_id` is
    /// represented by [`Request::metadata_user_id`] instead.
    pub metadata: BTreeMap<String, String>,
    pub reasoning: ReasoningConfig,
    pub output_format: Option<OutputFormat>,
    pub service_tier: Option<ServiceTier>,
    pub speed: Option<Speed>,
    /// Anthropic top-level `cache_control`.
    pub cache: Option<CacheControl>,
    /// OpenAI `prompt_cache_options`.
    pub prompt_cache_options: Option<PromptCacheOptions>,
    /// OpenAI `prompt_cache_retention` (an independent maximum-retention policy).
    pub prompt_cache_retention: Option<PromptCacheRetention>,
    /// OpenAI `moderation` configuration.
    pub moderation: Option<Value>,
    pub parallel_tool_calls: Option<bool>,
    pub store: Option<bool>,
    pub logprobs: Option<bool>,
    pub top_logprobs: Option<u64>,
    pub verbosity: Option<Verbosity>,
    pub safety_identifier: Option<String>,
    pub prompt_cache_key: Option<String>,
    /// OpenAI `stream_options.include_obfuscation`.
    pub include_obfuscation: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    pub role: Role,
    pub content: Vec<Block>,
    pub name: Option<String>,
    /// JSON pointer of this message in the source document.
    pub source_path: String,
}

impl Message {
    pub(crate) fn source_path_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.source_path.is_empty() {
            fallback
        } else {
            &self.source_path
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Block {
    Text(TextBlock),
    Image(ImageBlock),
    Document(DocumentBlock),
    Audio(AudioBlock),
    ToolUse(ToolUseBlock),
    ToolResult(ToolResultBlock),
    Thinking(ThinkingBlock),
    RedactedThinking(RedactedThinkingBlock),
    Refusal(RefusalBlock),
    /// A block with no IR equivalent (Anthropic server tool blocks, unknown types).
    Opaque(OpaqueBlock),
}

impl Block {
    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::Text(_) => "text",
            Self::Image(_) => "image",
            Self::Document(_) => "document",
            Self::Audio(_) => "audio",
            Self::ToolUse(_) => "tool_use",
            Self::ToolResult(_) => "tool_result",
            Self::Thinking(_) => "thinking",
            Self::RedactedThinking(_) => "redacted_thinking",
            Self::Refusal(_) => "refusal",
            Self::Opaque(_) => "opaque",
        }
    }

    /// JSON pointer of this block in the source document.
    pub(crate) fn source_path(&self) -> &str {
        match self {
            Self::Text(block) => &block.source_path,
            Self::Image(block) => &block.source_path,
            Self::Document(block) => &block.source_path,
            Self::Audio(block) => &block.source_path,
            Self::ToolUse(block) => &block.source_path,
            Self::ToolResult(block) => &block.source_path,
            Self::Thinking(block) => &block.source_path,
            Self::RedactedThinking(block) => &block.source_path,
            Self::Refusal(block) => &block.source_path,
            Self::Opaque(block) => &block.source_path,
        }
    }

    /// Source path, falling back to `fallback` for synthesized blocks.
    pub(crate) fn source_path_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        let path = self.source_path();
        if path.is_empty() { fallback } else { path }
    }
}

impl TextBlock {
    pub(crate) fn source_path_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.source_path.is_empty() {
            fallback
        } else {
            &self.source_path
        }
    }
}

impl ToolResultBlock {
    pub(crate) fn source_path_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.source_path.is_empty() {
            fallback
        } else {
            &self.source_path
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TextBlock {
    pub text: String,
    pub cache_control: Option<CacheControl>,
    /// Opaque citation objects from an Anthropic request/response.
    pub citations: Vec<Value>,
    /// Per-token log probabilities from an OpenAI source, kept for OpenAI targets.
    pub logprobs: Vec<Value>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageBlock {
    pub source: ImageSource,
    pub detail: Option<String>,
    pub cache_control: Option<CacheControl>,
    /// Anthropic image transformations object.
    pub transformations: Option<Value>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ImageSource {
    Base64 { media_type: String, data: String },
    Url(String),
    FileId(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DocumentBlock {
    pub source: DocumentSource,
    pub title: Option<String>,
    pub context: Option<String>,
    pub citations_enabled: Option<bool>,
    pub cache_control: Option<CacheControl>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DocumentSource {
    /// Base64-encoded document, normally `application/pdf`.
    Base64 {
        media_type: String,
        data: String,
    },
    /// Decoded plain text.
    PlainText {
        data: String,
    },
    /// A document assembled from text/image blocks.
    Content(Vec<Block>),
    Url(String),
    FileId(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AudioBlock {
    pub data: String,
    pub format: String,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolUseBlock {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// Raw input of a custom tool call. `Some` marks the call as a call to a
    /// custom (free-form input) tool; [`ToolUseBlock::input`] then holds the
    /// wrapped `{"input": ...}` object used by protocols without custom tools.
    pub custom_input: Option<String>,
    pub cache_control: Option<CacheControl>,
    pub caller: Option<Value>,
    pub toolset_name: Option<String>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolResultBlock {
    pub tool_use_id: String,
    pub content: Vec<Block>,
    pub is_error: Option<bool>,
    pub cache_control: Option<CacheControl>,
    pub toolset_name: Option<String>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThinkingBlock {
    pub text: String,
    pub signature: Option<String>,
    /// JSON pointer of the reasoning content in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RedactedThinkingBlock {
    pub data: String,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RefusalBlock {
    pub text: String,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OpaqueBlock {
    pub block_type: String,
    pub value: Value,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
    pub strict: Option<bool>,
    pub cache_control: Option<CacheControl>,
    pub kind: ToolKind,
    /// Input format of an OpenAI custom tool (`text` or `grammar`).
    pub custom_format: Option<Value>,
    /// JSON pointer of this tool in the source document.
    pub source_path: String,
    /// Source protocol marker of a client tool (Anthropic `type: "custom"`).
    pub marker: Option<String>,
}

impl Tool {
    pub(crate) fn source_path_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.source_path.is_empty() {
            fallback
        } else {
            &self.source_path
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolKind {
    Function,
    /// OpenAI custom tool (free-form text or grammar input).
    Custom,
    /// Anthropic server-side tool definition.
    Server(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolChoice {
    None,
    Auto,
    Required,
    Specific {
        name: String,
    },
    /// OpenAI `allowed_tools`; entries are normalized to the Responses flat
    /// shape (`{"type": "function", "name": ...}`).
    AllowedTools {
        mode: AllowedToolsMode,
        tools: Vec<Value>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AllowedToolsMode {
    Auto,
    Required,
}

impl AllowedToolsMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Required => "required",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ReasoningConfig {
    pub mode: Option<ReasoningMode>,
    pub effort: Option<Effort>,
    pub display: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReasoningMode {
    Disabled,
    Adaptive,
    Enabled { budget_tokens: u64 },
    BetweenTools,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effort {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OutputFormat {
    JsonObject,
    JsonSchema {
        name: Option<String>,
        description: Option<String>,
        schema: Value,
        strict: Option<bool>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceTier {
    Auto,
    Default,
    Flex,
    Scale,
    Priority,
    Fast,
    Ultrafast,
    Standard,
    Batch,
    StandardOnly,
}

/// OpenAI `verbosity` / `text.verbosity` request field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verbosity {
    Low,
    Medium,
    High,
}

/// Anthropic `speed` request field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Speed {
    Standard,
    Fast,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CacheControl {
    /// `None` means the protocol default.
    pub ttl: Option<CacheTtl>,
    /// JSON pointer of the source cache field, when known.
    pub source_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CacheTtl {
    FiveMinutes,
    OneHour,
    ThirtyMinutes,
    TwelveHours,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptCacheMode {
    Implicit,
    Explicit,
}

/// OpenAI `prompt_cache_options`, shared by Chat Completions and Responses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PromptCacheOptions {
    pub mode: Option<PromptCacheMode>,
    pub ttl: Option<CacheTtl>,
}

/// OpenAI `prompt_cache_retention`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptCacheRetention {
    InMemory,
    TwentyFourHours,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    /// Non-cached input tokens (Anthropic `input_tokens`).
    pub input_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cache_write_5m_tokens: Option<u64>,
    pub cache_write_1h_tokens: Option<u64>,
    /// Responses cache-write breakdown by minimum retention.
    pub cache_write_30m_tokens: Option<u64>,
    pub cache_write_12h_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub audio_input_tokens: Option<u64>,
    pub audio_output_tokens: Option<u64>,
    pub accepted_prediction_tokens: Option<u64>,
    pub rejected_prediction_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub service_tier: Option<ServiceTier>,
    pub web_search_requests: Option<u64>,
    pub web_fetch_requests: Option<u64>,
}

impl Usage {
    pub(crate) fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_write_tokens.is_none()
            && self.cache_write_5m_tokens.is_none()
            && self.cache_write_1h_tokens.is_none()
            && self.cache_write_30m_tokens.is_none()
            && self.cache_write_12h_tokens.is_none()
            && self.output_tokens.is_none()
            && self.reasoning_tokens.is_none()
            && self.audio_input_tokens.is_none()
            && self.audio_output_tokens.is_none()
            && self.accepted_prediction_tokens.is_none()
            && self.rejected_prediction_tokens.is_none()
            && self.total_tokens.is_none()
            && self.service_tier.is_none()
            && self.web_search_requests.is_none()
            && self.web_fetch_requests.is_none()
    }

    pub(crate) fn cache_write_total(&self) -> Option<u64> {
        if let Some(total) = self.cache_write_tokens {
            return Some(total);
        }
        let parts = [
            self.cache_write_5m_tokens,
            self.cache_write_1h_tokens,
            self.cache_write_30m_tokens,
            self.cache_write_12h_tokens,
        ];
        if parts.iter().all(Option::is_none) {
            return None;
        }
        Some(parts.into_iter().flatten().fold(0u64, u64::saturating_add))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Response {
    pub id: String,
    pub model: String,
    pub created_at: Option<i64>,
    pub content: Vec<Block>,
    pub stop: Option<StopReason>,
    pub stop_sequence: Option<String>,
    pub usage: Usage,
    pub service_tier: Option<ServiceTier>,
    pub system_fingerprint: Option<String>,
    /// OpenAI response metadata; shared by Chat Completions and Responses.
    pub metadata: BTreeMap<String, String>,
    /// Non-standard OpenAI audio response object.
    pub audio: Option<Value>,
    /// JSON pointer of the message object in the source document.
    pub source_message_path: String,
    /// JSON pointer of the stop reason in the source document.
    pub source_stop_path: String,
    /// JSON pointer of the usage object in the source document.
    pub source_usage_path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    PauseTurn,
    Refusal,
    ModelContextWindowExceeded,
    /// The provider interrupted the generation (DeepSeek
    /// `insufficient_system_resource`).
    InterruptedSystemResource,
    /// The provider aborted the generation (DeepSeek `aborted`).
    Aborted,
    ContentFilter,
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ErrorBody {
    pub kind: String,
    pub message: String,
    pub code: Option<String>,
    pub param: Option<String>,
    pub request_id: Option<String>,
}
