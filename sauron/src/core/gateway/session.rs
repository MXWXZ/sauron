use std::{sync::Arc, time::Duration};

use actix_cloud::{actix_web::http::header::HeaderMap, anyhow, memorydb::MemoryDB};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::core::entity::upstream_llms::Provider;

/// Header names carrying a session id, in precedence order.
const SESSION_HEADERS: &[&str] = &[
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
    pub upstream_model: String,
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

fn cache_key(vkid: HyUuid, provider: Provider, session_id: &str) -> String {
    format!(
        "route:session:{}:{}:{}",
        vkid,
        provider.as_str(),
        hex::encode(Sha256::digest(session_id.as_bytes()))
    )
}

/// Read a session route and refresh its TTL.
pub(super) async fn get(
    memorydb: &Arc<dyn MemoryDB>,
    vkid: HyUuid,
    provider: Provider,
    session_id: &str,
    ttl: Duration,
) -> Result<Option<SessionRoute>> {
    let key = cache_key(vkid, provider, session_id);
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
    vkid: HyUuid,
    provider: Provider,
    session_id: &str,
    route: &SessionRoute,
    ttl: Duration,
) -> Result<()> {
    let value = serde_json::to_string(route)?;
    memorydb
        .set_ex(&cache_key(vkid, provider, session_id), &value, &ttl)
        .await
}

/// Drop a stale session route.
pub(super) async fn delete(
    memorydb: &Arc<dyn MemoryDB>,
    vkid: HyUuid,
    provider: Provider,
    session_id: &str,
) -> Result<()> {
    memorydb
        .del(&cache_key(vkid, provider, session_id))
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_ne!(
            cache_key(a, Provider::OpenAI, "session"),
            cache_key(b, Provider::OpenAI, "session")
        );
        assert_ne!(
            cache_key(a, Provider::OpenAI, "session"),
            cache_key(a, Provider::Anthropic, "session")
        );
    }
}
