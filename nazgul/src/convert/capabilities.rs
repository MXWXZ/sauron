//! Target-protocol capabilities and shared media-type rules.
//!
//! Protocol limitations belong here instead of being scattered across the
//! decoders and encoders. Decoders keep source information in the IR; encoders
//! consult this module to decide whether the target can represent a construct.

/// OpenAI-documented text/code media types for file inputs.
///
/// `text/*` is handled generically; the `application/*` entries below are the
/// documented text/code formats whose media type does not start with `text/`.
const TEXT_APPLICATION_MEDIA_TYPES: &[&str] = &[
    "application/javascript",
    "application/typescript",
    "application/json",
    "application/json5",
    "application/x-json5",
    "application/x-ndjson",
    "application/toml",
    "application/x-toml",
    "application/yaml",
    "application/x-yaml",
    "application/x-protobuf",
    "application/graphql",
    "application/x-graphql",
    "application/x-php",
    "application/x-httpd-php",
    "application/x-httpd-php-source",
    "application/x-bash",
    "application/x-awk",
    "application/x-sql",
    "application/x-scala",
    "application/x-rust",
    "application/x-powershell",
    "application/x-terraform",
    "application/x-patch",
    "application/x-subrip",
    "application/csv",
    "application/x-iif",
    "message/rfc822",
];

/// Whether a media type is a documented text/code file type.
pub(crate) fn is_text_media_type(media_type: &str) -> bool {
    let media_type = media_type
        .split(';')
        .next()
        .unwrap_or(media_type)
        .trim()
        .to_ascii_lowercase();
    media_type.starts_with("text/") || TEXT_APPLICATION_MEDIA_TYPES.contains(&media_type.as_str())
}

/// Whether a media type is PDF.
pub(crate) fn is_pdf_media_type(media_type: &str) -> bool {
    media_type
        .split(';')
        .next()
        .unwrap_or(media_type)
        .trim()
        .eq_ignore_ascii_case("application/pdf")
}

/// Source field that carries a document's media type.
pub(crate) fn document_media_type_field(format: crate::Format) -> &'static str {
    match format {
        crate::Format::OpenAiChatCompletions => "file/file_data",
        crate::Format::OpenAiResponses => "file_data",
        crate::Format::AnthropicMessages => "source/media_type",
    }
}

/// Source field that carries a document URL.
pub(crate) fn document_url_field(format: crate::Format) -> &'static str {
    match format {
        // Chat Completions has no URL document source; this fallback is only
        // used for defensive loss reporting.
        crate::Format::OpenAiChatCompletions => "file/file_data",
        crate::Format::OpenAiResponses => "file_url",
        crate::Format::AnthropicMessages => "source/url",
    }
}

/// Whether a file id crosses the OpenAI/Anthropic file-id namespace boundary.
///
/// OpenAI Files API ids and Anthropic Files API ids are provider-scoped opaque
/// identifiers; copying one into the other protocol cannot resolve.
pub(crate) fn file_id_namespace_changes(from: crate::Format, to: crate::Format) -> bool {
    fn openai(format: crate::Format) -> bool {
        matches!(
            format,
            crate::Format::OpenAiChatCompletions | crate::Format::OpenAiResponses
        )
    }
    openai(from) != openai(to)
}

/// Both OpenAI protocols carry tool-call arguments as an opaque JSON string.
pub(crate) fn tool_arguments_are_strings(format: crate::Format) -> bool {
    matches!(
        format,
        crate::Format::OpenAiChatCompletions | crate::Format::OpenAiResponses
    )
}

/// Whether a URL visibly points at a PDF.
///
/// Anthropic only accepts URL document sources for PDFs. A URL without a
/// recognizable PDF extension is treated as non-PDF so we never emit a request
/// the target protocol forbids.
pub(crate) fn is_pdf_url(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim()
        .to_ascii_lowercase();
    path.ends_with(".pdf")
}

/// Whether a filename visibly points at a PDF.
pub(crate) fn is_pdf_filename(filename: &str) -> bool {
    filename.trim().to_ascii_lowercase().ends_with(".pdf")
}
