//! Client-to-upstream endpoint planning for future protocol conversion.
//!
//! Routing records the endpoint requested by the client separately from the
//! endpoint actually called on the upstream. Today the two are always identical;
//! once nazgul is integrated, [`plan`] will also return conversions and the
//! forwarding path will convert request/response bodies while collecting
//! `nazgul::Loss` values into the request-log loss field.

use crate::core::entity::upstream_llms::{Endpoint, Endpoints};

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
}

/// Whether `endpoints` can serve `request` through `upstream_endpoint`.
///
/// Both routing and cached-session validation go through this predicate.
/// Today only identity is supported; nazgul conversion candidates will extend
/// the matrix here.
pub fn supported(endpoints: &Endpoints, request: Endpoint, upstream_endpoint: Endpoint) -> bool {
    endpoints.contains(upstream_endpoint) && request == upstream_endpoint
}

/// Choose the upstream endpoint for `request`, or `None` when the upstream
/// cannot serve it.
///
/// Identity is preferred. This is the single extension point for nazgul
/// protocol conversion: add conversion candidates here once the conversion
/// matrix is available.
pub fn plan(endpoints: &Endpoints, request: Endpoint) -> Option<Conversion> {
    supported(endpoints, request, request).then_some(Conversion::identity(request))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoints(list: Vec<Endpoint>) -> Endpoints {
        Endpoints(list)
    }

    #[test]
    fn plans_identity_for_declared_endpoints() {
        let endpoints = endpoints(vec![
            Endpoint::OpenAiChatCompletions,
            Endpoint::AnthropicMessages,
        ]);
        for endpoint in [Endpoint::OpenAiChatCompletions, Endpoint::AnthropicMessages] {
            let conversion = plan(&endpoints, endpoint).unwrap();
            assert_eq!(conversion.request, endpoint);
            assert_eq!(conversion.upstream, endpoint);
            assert!(supported(&endpoints, endpoint, endpoint));
        }
    }

    #[test]
    fn rejects_undeclared_endpoints() {
        let endpoints = endpoints(vec![Endpoint::AnthropicMessages]);
        assert!(plan(&endpoints, Endpoint::OpenAiChatCompletions).is_none());
        assert!(!supported(
            &endpoints,
            Endpoint::OpenAiChatCompletions,
            Endpoint::AnthropicMessages
        ));
    }
}
