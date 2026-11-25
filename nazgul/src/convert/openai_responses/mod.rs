pub(crate) mod content;
pub(crate) mod error;
pub(crate) mod items;
pub(crate) mod request;
pub(crate) mod response;
pub(crate) mod stream;

/// Top-level request fields handled by the decoder.
pub(crate) const REQUEST_KEYS: &[&str] = &[
    "model",
    "input",
    "instructions",
    "max_output_tokens",
    "temperature",
    "top_p",
    "stream",
    "stream_options",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning",
    "text",
    "metadata",
    "user",
    "safety_identifier",
    "prompt_cache_key",
    "prompt_cache_options",
    "prompt_cache_retention",
    "service_tier",
    "store",
    "top_logprobs",
    "previous_response_id",
    "conversation",
    "background",
    "background_options",
    "include",
    "max_tool_calls",
    "truncation",
    "context_management",
    "prompt",
    "access_programs",
    "image",
    "moderation",
];

/// Input item fields handled by the decoder.
pub(crate) const INPUT_ITEM_KEYS: &[&str] = &[
    "type",
    "id",
    "role",
    "content",
    "status",
    "phase",
    "call_id",
    "name",
    "arguments",
    "input",
    "output",
    "encrypted_content",
    "summary",
    "caller",
    "namespace",
];
