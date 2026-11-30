use std::{sync::Arc, time::Duration};

use actix_cloud::{actix_web::http::header::HeaderMap, memorydb::MemoryDB};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::core::{
    cache,
    entity::{router_policies, upstream_llms::Endpoint},
};

/// Header names carrying a session id, in precedence order. `x-sauron-session`
/// lets clients override the detected key explicitly; Claude Code sends both
/// its agent and session ids, and the agent id is the finer-grained key.
const SESSION_HEADERS: &[&str] = &[
    "x-sauron-session",
    "x-claude-code-agent-id",
    "x-claude-code-session-id",
    "x-opencode-session",
    "session-id",
    "x-session-id",
];
/// Codex carries the session id inside this JSON header.
const CODEX_METADATA_HEADER: &str = "x-codex-turn-metadata";

/// Cached full route of a gateway session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SessionRoute {
    pub upstream_llm_id: HyUuid,
    pub upstream_llm_name: String,
    /// Model that replaces the client-requested model; `None` passes the
    /// client model through unchanged.
    #[serde(default)]
    pub upstream_model: Option<String>,
    /// Endpoint actually called on the upstream when the session was routed;
    /// absent in legacy entries and treated as identity.
    #[serde(default)]
    pub upstream_endpoint: Option<Endpoint>,
    /// Router policy that produced the route, when there is one.
    #[serde(default)]
    pub router_policy_id: Option<HyUuid>,
    #[serde(default)]
    pub router_policy_name: Option<String>,
    /// Fingerprint of the routing policy configuration when the session was
    /// routed; entries without it are upgraded on their next request.
    #[serde(default)]
    pub router_policy_version: Option<String>,
}

/// Fingerprint of the routing-relevant configuration of `policy`; sessions are
/// dropped when it changes. Fields that do not affect routing (`name`,
/// `last_error`, timestamps) and `model_schema` are ignored.
pub(super) fn policy_version(policy: &router_policies::Model) -> String {
    let mut hasher = Sha256::new();
    hasher.update(policy.priority.to_le_bytes());
    hasher.update([u8::from(policy.enable)]);
    for value in [
        policy.condition.as_str(),
        policy.policy.as_str(),
        policy.conversion.as_str(),
    ] {
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Extract the session id from the request headers.
pub(super) fn extract_session_id(headers: &HeaderMap) -> Option<String> {
    for name in SESSION_HEADERS {
        if let Some(value) = headers.get(*name).and_then(|v| v.to_str().ok()) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    let value = headers
        .get(CODEX_METADATA_HEADER)
        .and_then(|v| v.to_str().ok())?;
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    let session_id = value.get("session_id")?.as_str()?.trim();
    (!session_id.is_empty()).then(|| session_id.to_owned())
}

fn cache_key(request_endpoint: Endpoint, vkid: HyUuid, session_id: &str) -> String {
    format!(
        "route:session:{}:{}:{}",
        request_endpoint.as_str(),
        vkid,
        hex::encode(Sha256::digest(session_id.as_bytes()))
    )
}

/// Read a session route and refresh its TTL.
pub(super) async fn get(
    memorydb: &Arc<dyn MemoryDB>,
    request_endpoint: Endpoint,
    vkid: HyUuid,
    session_id: &str,
    ttl: Duration,
) -> Result<Option<SessionRoute>> {
    let key = cache_key(request_endpoint, vkid, session_id);
    let Some(value) = memorydb.get_ex(&key, &ttl).await? else {
        return Ok(None);
    };
    match serde_json::from_str(&value) {
        Ok(route) => Ok(Some(route)),
        Err(err) => {
            memorydb.del(&key).await?;
            Err(anyhow::Error::from(err))
        }
    }
}

/// Store a session route with `ttl`.
pub(super) async fn set(
    memorydb: &Arc<dyn MemoryDB>,
    request_endpoint: Endpoint,
    vkid: HyUuid,
    session_id: &str,
    route: &SessionRoute,
    ttl: Duration,
) -> Result<()> {
    cache::set_json_ex(
        memorydb,
        &cache_key(request_endpoint, vkid, session_id),
        route,
        &ttl,
    )
    .await
}

/// Drop a stale session route.
pub(super) async fn delete(
    memorydb: &Arc<dyn MemoryDB>,
    request_endpoint: Endpoint,
    vkid: HyUuid,
    session_id: &str,
) -> Result<()> {
    cache::delete(memorydb, &cache_key(request_endpoint, vkid, session_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::entity::router_policies::{self, ConversionMode};

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                actix_cloud::actix_web::http::header::HeaderName::from_bytes(name.as_bytes())
                    .unwrap(),
                value.parse().unwrap(),
            );
        }
        headers
    }

    #[test]
    fn extracts_in_precedence_order() {
        let headers = headers(&[
            ("x-session-id", "last"),
            ("session-id", "second"),
            ("x-opencode-session", "first"),
        ]);
        assert_eq!(extract_session_id(&headers).as_deref(), Some("first"));
    }

    #[test]
    fn sauron_session_takes_precedence() {
        let headers = headers(&[
            ("x-claude-code-agent-id", "agent"),
            ("x-claude-code-session-id", "session"),
            ("x-sauron-session", "custom"),
        ]);
        assert_eq!(extract_session_id(&headers).as_deref(), Some("custom"));
    }

    #[test]
    fn claude_code_agent_id_precedes_session_id() {
        let both = headers(&[
            ("x-claude-code-session-id", "session"),
            ("x-opencode-session", "opencode"),
            ("x-claude-code-agent-id", "agent"),
        ]);
        assert_eq!(extract_session_id(&both).as_deref(), Some("agent"));

        let session_only = headers(&[("x-claude-code-session-id", "session")]);
        assert_eq!(
            extract_session_id(&session_only).as_deref(),
            Some("session")
        );
    }

    #[test]
    fn extracts_codex_metadata() {
        let headers = headers(&[("x-codex-turn-metadata", r#"{"session_id":"codex-session"}"#)]);
        assert_eq!(
            extract_session_id(&headers).as_deref(),
            Some("codex-session")
        );
    }

    #[test]
    fn rejects_empty_and_invalid() {
        assert!(extract_session_id(&headers(&[("x-session-id", " ")])).is_none());
        assert!(extract_session_id(&headers(&[("x-codex-turn-metadata", "not-json")])).is_none());
        assert!(extract_session_id(&HeaderMap::new()).is_none());
    }

    #[test]
    fn cache_key_is_scoped() {
        let a = HyUuid::new();
        let b = HyUuid::new();
        let anthropic = Endpoint::AnthropicMessages;
        let openai = Endpoint::OpenAiChatCompletions;
        assert_ne!(
            cache_key(anthropic, a, "session"),
            cache_key(anthropic, b, "session")
        );
        assert_ne!(
            cache_key(anthropic, a, "session"),
            cache_key(anthropic, a, "other")
        );
        assert_ne!(
            cache_key(anthropic, a, "session"),
            cache_key(openai, a, "session")
        );
    }

    #[test]
    fn accepts_legacy_routes_without_policy() {
        let id = HyUuid::new();
        let route: SessionRoute = serde_json::from_value(serde_json::json!({
            "upstream_llm_id": id,
            "upstream_llm_name": "upstream",
            "upstream_model": "model",
        }))
        .unwrap();
        assert_eq!(route.upstream_llm_id, id);
        assert_eq!(route.upstream_model.as_deref(), Some("model"));
        assert_eq!(route.upstream_endpoint, None);
        assert_eq!(route.router_policy_id, None);
        assert_eq!(route.router_policy_name, None);
        assert_eq!(route.router_policy_version, None);
    }

    #[test]
    fn accepts_passthrough_model() {
        let id = HyUuid::new();
        let route: SessionRoute = serde_json::from_value(serde_json::json!({
            "upstream_llm_id": id,
            "upstream_llm_name": "upstream",
            "upstream_model": null,
        }))
        .unwrap();
        assert_eq!(route.upstream_model, None);
    }

    #[test]
    fn policy_version_tracks_routing_configuration() {
        let policy = router_policies::Model {
            priority: 1,
            condition: "true".to_owned(),
            policy: r#""a.b""#.to_owned(),
            enable: true,
            ..Default::default()
        };
        let version = policy_version(&policy);
        assert_eq!(version, policy_version(&policy.clone()));

        // Fields that do not affect routing are ignored.
        let mut same = policy.clone();
        same.name = "renamed".to_owned();
        same.last_error = Some("error".to_owned());
        assert_eq!(version, policy_version(&same));

        // Fields that do affect routing change the version.
        let mut changed = policy.clone();
        changed.condition = "false".to_owned();
        assert_ne!(version, policy_version(&changed));
        changed = policy.clone();
        changed.policy = r#""c.d""#.to_owned();
        assert_ne!(version, policy_version(&changed));
        changed = policy.clone();
        changed.priority += 1;
        assert_ne!(version, policy_version(&changed));
        changed = policy.clone();
        changed.enable = false;
        assert_ne!(version, policy_version(&changed));
        changed = policy.clone();
        changed.conversion = ConversionMode::Never;
        assert_ne!(version, policy_version(&changed));
    }
}
