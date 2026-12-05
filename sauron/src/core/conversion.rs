//! Client-to-upstream endpoint planning for protocol conversion.
//!
//! [`plan`] decides whether an upstream serves a request natively or through a
//! nazgul conversion; the forwarding path collects the resulting `nazgul::Loss`
//! values into the request log.

use nazgul::{ConversionOptions, Format, Loss, MaxTokensField, StreamUsage, TimestampPolicy};
use serde_json::Value;

use crate::core::entity::{
    request_logs::ConversionLosses,
    router_policies::ConversionMode,
    upstream_llms::{Endpoint, Endpoints},
};

/// The endpoint mapping chosen for one upstream attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conversion {
    /// Endpoint requested by the client.
    pub request: Endpoint,
    /// Endpoint actually called on the upstream.
    pub upstream: Endpoint,
}

impl Conversion {
    /// Identity mapping: the upstream serves the requested endpoint directly.
    pub const fn identity(endpoint: Endpoint) -> Self {
        Self {
            request: endpoint,
            upstream: endpoint,
        }
    }

    /// Whether the upstream natively serves the client endpoint.
    pub fn is_native(self) -> bool {
        self.request == self.upstream
    }
}

impl TryFrom<Endpoint> for Format {
    type Error = &'static str;

    fn try_from(endpoint: Endpoint) -> Result<Self, Self::Error> {
        Ok(match endpoint {
            Endpoint::OpenAiChatCompletions => Self::OpenAiChatCompletions,
            Endpoint::OpenAiResponses => Self::OpenAiResponses,
            Endpoint::AnthropicMessages => Self::AnthropicMessages,
            // Token counting is native-only and has no conversion format.
            Endpoint::AnthropicCountTokens => {
                return Err("token counting has no conversion format");
            }
        })
    }
}

/// Whether `endpoints` can serve `request` through `upstream_endpoint` under
/// `mode`; used by routing and cached-session validation.
pub fn supported(
    endpoints: &Endpoints,
    request: Endpoint,
    upstream_endpoint: Endpoint,
    mode: ConversionMode,
) -> bool {
    plan(endpoints, request)
        .filter(|conversion| allows(mode, *conversion))
        .is_some_and(|conversion| conversion.upstream == upstream_endpoint)
}

/// Choose the upstream endpoint for `request`, or `None` when the upstream
/// cannot serve it.
///
/// A native endpoint is always preferred; otherwise the conversion targets are
/// tried in protocol-family order (Anthropic → Responses → Chat, Responses →
/// Chat → Anthropic, Chat → Responses → Anthropic). The caller applies the
/// policy's [`ConversionMode`] through [`allows`] and [`order`].
pub fn plan(endpoints: &Endpoints, request: Endpoint) -> Option<Conversion> {
    if endpoints.contains(request) {
        return Some(Conversion::identity(request));
    }
    let upstream = conversion_target(endpoints, request)?;
    Some(Conversion { request, upstream })
}

/// First declared conversion target for `request`.
fn conversion_target(endpoints: &Endpoints, request: Endpoint) -> Option<Endpoint> {
    let candidates: &[Endpoint] = match request {
        Endpoint::AnthropicMessages => {
            &[Endpoint::OpenAiResponses, Endpoint::OpenAiChatCompletions]
        }
        Endpoint::OpenAiResponses => {
            &[Endpoint::OpenAiChatCompletions, Endpoint::AnthropicMessages]
        }
        Endpoint::OpenAiChatCompletions => {
            &[Endpoint::OpenAiResponses, Endpoint::AnthropicMessages]
        }
        // Token counting exists only in the Anthropic protocol; the other
        // providers have no equivalent endpoint to convert to.
        Endpoint::AnthropicCountTokens => &[],
    };
    candidates
        .iter()
        .copied()
        .find(|target| endpoints.contains(*target))
}

/// Whether `mode` permits `conversion`.
pub fn allows(mode: ConversionMode, conversion: Conversion) -> bool {
    mode != ConversionMode::Never || conversion.is_native()
}

/// Order `items` according to `mode`.
///
/// `native_first` stable-partitions native candidates ahead of converted ones
/// unless every native candidate is saturated; in that case the supplied order
/// is kept, so a converted candidate the caller ranked first is not pushed
/// behind saturated natives. `always` keeps the supplied order.
pub fn order<T>(
    mode: ConversionMode,
    items: &mut [T],
    conversion: impl Fn(&T) -> Conversion,
    saturated: impl Fn(&T) -> bool,
) {
    if mode != ConversionMode::NativeFirst {
        return;
    }
    let all_native_saturated = items
        .iter()
        .filter(|item| conversion(*item).is_native())
        .all(saturated);
    if !all_native_saturated {
        items.sort_by_key(|item| !conversion(item).is_native());
    }
}

/// Whether `payload` asks for OpenAI stream usage.
pub fn include_usage_requested(payload: &Value) -> bool {
    payload
        .pointer("/stream_options/include_usage")
        .and_then(Value::as_bool)
        == Some(true)
}

/// Whether the client asked for stream usage, mirroring
/// `stream_options.include_usage` for OpenAI Chat Completions clients.
pub fn stream_usage(payload: &Value, request: Endpoint) -> StreamUsage {
    if request == Endpoint::OpenAiChatCompletions && include_usage_requested(payload) {
        StreamUsage::Include
    } else {
        StreamUsage::Omit
    }
}

/// Request-log loss payload, `None` when the conversion was lossless.
pub fn loss_payload(losses: Vec<Loss>) -> Option<ConversionLosses> {
    (!losses.is_empty()).then_some(ConversionLosses(losses))
}

/// Compatibility-first options used for every gateway conversion.
pub fn options(stream_usage: StreamUsage) -> ConversionOptions {
    ConversionOptions {
        timestamp: TimestampPolicy::Now,
        max_tokens_field: MaxTokensField::MaxTokens,
        stream_usage,
        ..ConversionOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(list: &[Endpoint]) -> Endpoints {
        Endpoints(list.to_vec())
    }

    fn planned(list: &[Endpoint], request: Endpoint) -> Option<Endpoint> {
        plan(&declared(list), request).map(|conversion| conversion.upstream)
    }

    #[test]
    fn plans_identity_when_declared() {
        let endpoints = declared(&[
            Endpoint::OpenAiChatCompletions,
            Endpoint::OpenAiResponses,
            Endpoint::AnthropicMessages,
        ]);
        for endpoint in [
            Endpoint::OpenAiChatCompletions,
            Endpoint::OpenAiResponses,
            Endpoint::AnthropicMessages,
        ] {
            let conversion = plan(&endpoints, endpoint).unwrap();
            assert!(conversion.is_native());
            assert_eq!(conversion.request, endpoint);
            assert_eq!(conversion.upstream, endpoint);
        }
    }

    #[test]
    fn conversion_targets_follow_protocol_preference() {
        use Endpoint::*;
        let cases = [
            (
                AnthropicMessages,
                &[OpenAiResponses, OpenAiChatCompletions][..],
                OpenAiResponses,
            ),
            (
                AnthropicMessages,
                &[OpenAiChatCompletions],
                OpenAiChatCompletions,
            ),
            (
                OpenAiResponses,
                &[OpenAiChatCompletions, AnthropicMessages],
                OpenAiChatCompletions,
            ),
            (OpenAiResponses, &[AnthropicMessages], AnthropicMessages),
            (
                OpenAiChatCompletions,
                &[OpenAiResponses, AnthropicMessages],
                OpenAiResponses,
            ),
            (
                OpenAiChatCompletions,
                &[AnthropicMessages],
                AnthropicMessages,
            ),
        ];
        for (request, endpoints, expected) in cases {
            assert_eq!(planned(endpoints, request), Some(expected), "{request:?}");
        }
    }

    #[test]
    fn count_tokens_is_native_only() {
        use Endpoint::*;
        // No endpoint can serve count_tokens through a conversion.
        assert!(
            plan(
                &declared(&[AnthropicMessages, OpenAiResponses, OpenAiChatCompletions]),
                AnthropicCountTokens
            )
            .is_none()
        );
        assert!(!supported(
            &declared(&[AnthropicMessages]),
            AnthropicCountTokens,
            AnthropicMessages,
            ConversionMode::Always,
        ));

        // A declared count_tokens endpoint is served natively.
        let endpoints = declared(&[AnthropicMessages, AnthropicCountTokens]);
        let conversion = plan(&endpoints, AnthropicCountTokens).unwrap();
        assert!(conversion.is_native());
        assert_eq!(conversion.upstream, AnthropicCountTokens);
        assert!(supported(
            &endpoints,
            AnthropicCountTokens,
            AnthropicCountTokens,
            ConversionMode::Never,
        ));
    }

    #[test]
    fn empty_endpoints_have_no_target() {
        assert!(plan(&Endpoints::default(), Endpoint::AnthropicMessages).is_none());
    }

    #[test]
    fn supported_matches_the_planned_endpoint() {
        let endpoints = declared(&[Endpoint::OpenAiChatCompletions, Endpoint::OpenAiResponses]);
        assert!(supported(
            &endpoints,
            Endpoint::AnthropicMessages,
            Endpoint::OpenAiResponses,
            ConversionMode::Always,
        ));
        assert!(!supported(
            &endpoints,
            Endpoint::AnthropicMessages,
            Endpoint::OpenAiChatCompletions,
            ConversionMode::Always,
        ));
        assert!(supported(
            &endpoints,
            Endpoint::OpenAiChatCompletions,
            Endpoint::OpenAiChatCompletions,
            ConversionMode::Never,
        ));
        assert!(!supported(
            &endpoints,
            Endpoint::AnthropicMessages,
            Endpoint::OpenAiResponses,
            ConversionMode::Never,
        ));
    }

    #[test]
    fn modes_gate_and_order_conversions() {
        let native = Conversion::identity(Endpoint::AnthropicMessages);
        let converted = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        assert!(allows(ConversionMode::Never, native));
        assert!(!allows(ConversionMode::Never, converted));
        assert!(allows(ConversionMode::NativeFirst, converted));
        assert!(allows(ConversionMode::Always, converted));

        let mut items = vec![converted, native];
        order(
            ConversionMode::NativeFirst,
            &mut items,
            |item| *item,
            |_| false,
        );
        assert_eq!(items, vec![native, converted]);

        let mut items = vec![converted, native];
        order(
            ConversionMode::Always,
            &mut items,
            |item| *item,
            |_| panic!("saturation is only consulted for native_first"),
        );
        assert_eq!(items, vec![converted, native]);
    }

    #[test]
    fn native_first_order_is_stable() {
        let native_a = Conversion::identity(Endpoint::AnthropicMessages);
        let converted_b = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiResponses,
        };
        let native_c = Conversion::identity(Endpoint::AnthropicMessages);
        let converted_d = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let mut items = vec![converted_b, native_a, converted_d, native_c];
        order(
            ConversionMode::NativeFirst,
            &mut items,
            |item| *item,
            |_| false,
        );
        assert_eq!(items, vec![native_a, native_c, converted_b, converted_d]);
    }

    #[test]
    fn saturated_natives_keep_the_supplied_order() {
        let native = Conversion::identity(Endpoint::AnthropicMessages);
        let converted = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let mut items = vec![converted, native];
        order(
            ConversionMode::NativeFirst,
            &mut items,
            |item| *item,
            |item| item.is_native(),
        );
        assert_eq!(items, vec![converted, native]);
    }

    #[test]
    fn one_free_native_restores_native_first_order() {
        let converted = Conversion {
            request: Endpoint::AnthropicMessages,
            upstream: Endpoint::OpenAiChatCompletions,
        };
        let free_native = Conversion::identity(Endpoint::AnthropicMessages);
        let mut items = vec![(converted, false), (free_native, false), (converted, true)];
        order(
            ConversionMode::NativeFirst,
            &mut items,
            |item| item.0,
            |item| item.1,
        );
        assert_eq!(
            items,
            vec![(free_native, false), (converted, false), (converted, true)]
        );
    }

    #[test]
    fn stream_usage_requires_chat_and_opt_in() {
        let payload = serde_json::json!({"stream_options": {"include_usage": true}});
        assert!(include_usage_requested(&payload));
        assert_eq!(
            stream_usage(&payload, Endpoint::OpenAiChatCompletions),
            StreamUsage::Include
        );
        assert_eq!(
            stream_usage(&payload, Endpoint::OpenAiResponses),
            StreamUsage::Omit
        );
        assert_eq!(
            stream_usage(&serde_json::json!({}), Endpoint::OpenAiChatCompletions),
            StreamUsage::Omit
        );
    }

    #[test]
    fn compatibility_options_override_nazgul_defaults() {
        let options = options(StreamUsage::Include);
        assert_eq!(options.timestamp, TimestampPolicy::Now);
        assert_eq!(options.max_tokens_field, MaxTokensField::MaxTokens);
        assert_eq!(options.stream_usage, StreamUsage::Include);
        assert!(!options.strict);
    }
}
