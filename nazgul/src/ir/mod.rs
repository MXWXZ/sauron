//! Protocol-neutral intermediate representation: a superset of the supported
//! endpoints, with protocol-specific extras kept for loss reporting.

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
    /// JSON pointer of the source tool-choice field. Chat's legacy
    /// `function_call` is flat and named differently from `tool_choice`.
    pub tool_choice_source_path: String,
    pub max_tokens: Option<u64>,
    /// JSON pointer of the token limit in the source document; the field name
    /// differs per protocol and cannot be inferred.
    pub max_tokens_source_path: String,
    pub temperature: Option<serde_json::Number>,
    pub top_p: Option<serde_json::Number>,
    pub top_k: Option<u64>,
    pub stop_sequences: Vec<String>,
    pub stream: bool,
    /// Stable user identifier (`user` in the OpenAI protocols,
    /// `metadata.user_id` in Anthropic Messages).
    pub metadata_user_id: Option<String>,
    /// JSON pointer of the source field that supplied `metadata_user_id`.
    pub metadata_user_id_path: String,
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
    /// OpenAI hosted web-search configuration, canonicalized to the Responses
    /// `web_search` tool shape (Chat Completions carries it in
    /// `web_search_options`).
    pub web_search_tool: Option<WebSearchTool>,
    /// Prompt-cache diagnostics comparison requested by the client.
    pub cache_comparison: Option<CacheComparison>,
    /// OpenAI `prompt_cache_retention` (an independent maximum-retention policy).
    pub prompt_cache_retention: Option<PromptCacheRetention>,
    /// OpenAI `moderation` configuration.
    pub moderation: Option<Value>,
    pub parallel_tool_calls: Option<bool>,
    pub store: Option<bool>,
    /// JSON pointer of an explicit source `store` field. Empty when the value
    /// comes from a protocol default.
    pub store_source_path: String,
    pub logprobs: Option<bool>,
    pub top_logprobs: Option<u64>,
    pub verbosity: Option<Verbosity>,
    pub safety_identifier: Option<String>,
    pub prompt_cache_key: Option<String>,
    /// OpenAI `stream_options.include_obfuscation`.
    pub include_obfuscation: Option<bool>,
    /// Responses `include` entries, preserved verbatim so each target encoder
    /// can decide whether it realizes, approximates or drops them.
    pub include: Vec<String>,
    /// Whether the request should only populate the prompt cache without
    /// generating output (Responses `prompt_cache_options.prewarm` / Anthropic
    /// `max_tokens: 0`).
    pub prewarm: bool,
    /// Whether the source request ended with an assistant message whose special
    /// semantics (Anthropic prefill) the target must account for.
    pub prefill: bool,
}

impl Request {
    /// JSON pointer of the tool-choice source field.
    pub(crate) fn tool_choice_path(&self) -> &str {
        if self.tool_choice_source_path.is_empty() {
            "/tool_choice"
        } else {
            &self.tool_choice_source_path
        }
    }

    /// Number of explicit cache breakpoints carried by the source request.
    pub(crate) fn cache_breakpoint_count(&self) -> usize {
        self.system
            .iter()
            .filter(|block| block.cache_control.is_some())
            .count()
            + self
                .messages
                .iter()
                .flat_map(|message| &message.content)
                .filter(|block| block.cache_control().is_some())
                .count()
    }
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
    pub(crate) fn cache_control(&self) -> Option<&CacheControl> {
        match self {
            Self::Text(block) => block.cache_control.as_ref(),
            Self::Image(block) => block.cache_control.as_ref(),
            Self::Document(block) => block.cache_control.as_ref(),
            Self::Audio(_) => None,
            Self::ToolUse(block) => block.cache_control.as_ref(),
            Self::ToolResult(block) => block.cache_control.as_ref(),
            Self::Thinking(_) | Self::RedactedThinking(_) | Self::Refusal(_) | Self::Opaque(_) => {
                None
            }
        }
    }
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
    /// URL citation annotations in the canonical flat form
    /// (`{type, url, title, start_index, end_index}`), shared by Chat
    /// Completions and Responses.
    pub annotations: Vec<Value>,
    /// JSON pointer of the annotation array in the source document. Empty means
    /// the annotations live at `<block path>/annotations`.
    pub annotations_path: String,
    /// Per-token log probabilities from an OpenAI source, kept for OpenAI targets.
    pub logprobs: Vec<Value>,
    /// JSON pointer of the logprob array in the source document. Chat stores
    /// token logprobs on the choice, not inside the message content.
    pub logprobs_path: String,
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
    /// Raw JSON argument string from a string-based protocol (Chat
    /// Completions / Responses), when it parsed to an object. Preserving it
    /// avoids changing number precision or literal formatting during a
    /// conversion between those protocols.
    pub raw_arguments: Option<String>,
    pub cache_control: Option<CacheControl>,
    pub caller: Option<Value>,
    pub toolset_name: Option<String>,
    /// JSON pointer of this block in the source document.
    pub source_path: String,
}

impl ToolUseBlock {
    /// Argument string for Chat Completions / Responses targets.
    pub(crate) fn arguments_string(&self) -> String {
        self.raw_arguments
            .clone()
            .unwrap_or_else(|| serde_json::to_string(&self.input).unwrap_or_else(|_| "{}".into()))
    }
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
    /// Tool-search deferral, shared by Anthropic and Responses tools.
    pub defer_loading: Option<bool>,
    /// Invocation contexts (`direct` / `programmatic`), shared by Anthropic and
    /// Responses tools.
    pub allowed_callers: Option<Vec<String>>,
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
    /// A forced hosted/server tool choice (Responses hosted `tool_choice`,
    /// Anthropic server tool choice). Kept distinct from [`ToolChoice::Specific`]
    /// so a same-named client tool cannot be selected by mistake.
    Hosted {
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

/// OpenAI hosted web-search configuration in the Responses `web_search` tool
/// shape, with the source pointer for loss reporting.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WebSearchTool {
    pub value: Value,
    pub source_path: String,
}

/// Prompt-cache diagnostics comparison requested by the client
/// (`diagnostics.previous_message_id` in Anthropic Messages,
/// `prompt_cache_options.comparison_response_id` in OpenAI Responses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CacheComparison {
    /// `None` means the source supplied an explicit null: diagnostics were
    /// requested without a comparison response.
    pub response_id: Option<String>,
    /// JSON pointer of the source field that carried the comparison.
    pub source_path: String,
}

/// Prompt-cache diagnostics reported in a response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CacheDiagnostics {
    pub kind: CacheDiagnosticsKind,
    /// JSON pointer of the source diagnostics object.
    pub source_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CacheDiagnosticsKind {
    Hit,
    Miss {
        reason: CacheMissReason,
        cache_missed_tokens: Option<u64>,
        /// Responses-only reusable-prefix token count.
        comparison_reusable_tokens: Option<u64>,
    },
    ComparisonResponseNotFound,
    Unavailable,
    /// Anthropic reports a null reason while the comparison is pending.
    Pending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CacheMissReason {
    ModelChanged,
    PromptCacheKeyChanged,
    ToolsChanged,
    TextFormatChanged,
    ReasoningEffortChanged,
    VerbosityChanged,
    ContextCompacted,
    InputChanged,
    ServiceTierChanged,
    MessagesChanged,
    SystemChanged,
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
    /// Anthropic usage `speed`; OpenAI reports fast mode as `priority`.
    pub speed: Option<Speed>,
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
            && self.speed.is_none()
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
    /// The source did not carry usage and the decoder synthesized zero usage.
    /// Targets whose usage field is optional must still emit it so the reported
    /// [`crate::Loss`] describes the actual output.
    pub usage_synthesized: bool,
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
    /// Responses response-level `reasoning` configuration, preserved so target
    /// encoders can report that they cannot represent it.
    pub reasoning: Option<Value>,
    /// OpenAI response moderation results, shared by Chat Completions and
    /// Responses.
    pub moderation: Option<Value>,
    /// Prompt-cache diagnostics reported by the provider.
    pub cache_diagnostics: Option<CacheDiagnostics>,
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

/// Wire dialect of an error body. Chat Completions and Responses share the
/// OpenAI error envelope, while Anthropic Messages uses a different one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorDialect {
    OpenAi,
    Anthropic,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ErrorBody {
    pub kind: String,
    pub message: String,
    pub code: Option<String>,
    pub param: Option<String>,
    pub request_id: Option<String>,
    /// JSON pointer of the source field that supplied `kind` (or the target
    /// field when the source carried none).
    pub type_source_path: String,
    /// JSON pointers of the source fields for the other error members.
    pub code_source_path: String,
    pub param_source_path: String,
    pub misalignment_source_path: String,
    /// OpenAI error `misalignment` details (shared by Chat and Responses).
    pub misalignment: Option<Value>,
    /// Dialect the error envelope was decoded from.
    pub dialect: ErrorDialect,
}

impl ErrorBody {
    /// Prefix the error member source paths, for an error nested below a
    /// wrapper such as a failed Responses event.
    pub(crate) fn rebase_source_paths(&mut self, base: &str) {
        for path in [
            &mut self.type_source_path,
            &mut self.code_source_path,
            &mut self.param_source_path,
            &mut self.misalignment_source_path,
        ] {
            if path.starts_with('/') {
                *path = format!("{base}{path}");
            }
        }
    }
}
