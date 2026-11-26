//! Cache-only quota cooldown of upstreams.
//!
//! Unlike [`crate::core::upstream_health`], this state is not related to
//! consecutive failures. It records when an upstream may next become usable
//! after exhausting a daily or monthly quota.

use std::{sync::Arc, time::Duration};

use actix_cloud::{
    chrono::{DateTime, Utc},
    memorydb::MemoryDB,
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::core::cache;

#[derive(Debug, Deserialize, Serialize)]
struct CachedCooldown {
    until: i64,
    reason: String,
}

/// Cached quota cooldown state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LimitState {
    pub cooldown_until: Option<DateTime<Utc>>,
    pub reason: Option<String>,
}

fn cooldown_key(id: HyUuid) -> String {
    format!("upstream:limit:{id}:cooldown")
}

async fn load(
    memorydb: &Arc<dyn MemoryDB>,
    id: HyUuid,
    now: DateTime<Utc>,
) -> Option<CachedCooldown> {
    match cache::get_json::<CachedCooldown>(memorydb, &cooldown_key(id)).await {
        Ok(Some(cached)) => {
            let until = DateTime::from_timestamp_millis(cached.until)?;
            (until > now).then_some(cached)
        }
        Ok(None) => None,
        Err(err) => {
            warn!(upstream_id = %id, error = %err, "failed to read upstream quota cooldown");
            None
        }
    }
}

/// Read the quota cooldown state of `id`.
pub async fn get(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> LimitState {
    load(memorydb, id, Utc::now())
        .await
        .map(|cached| LimitState {
            cooldown_until: DateTime::from_timestamp_millis(cached.until),
            reason: Some(cached.reason),
        })
        .unwrap_or_default()
}

/// Read the active quota cooldown deadline of `id`, or `None`.
pub async fn cooldown_until(
    memorydb: &Arc<dyn MemoryDB>,
    id: HyUuid,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    load(memorydb, id, now)
        .await
        .and_then(|cached| DateTime::from_timestamp_millis(cached.until))
}

/// Set the quota cooldown of `id` until `until`.
pub async fn set_cooldown(
    memorydb: &Arc<dyn MemoryDB>,
    id: HyUuid,
    until: DateTime<Utc>,
    reason: &str,
) -> Result<()> {
    let now = Utc::now();
    if until <= now {
        return clear(memorydb, id).await;
    }
    let ttl = (until - now).to_std().unwrap_or(Duration::from_secs(1));
    cache::set_json_ex(
        memorydb,
        &cooldown_key(id),
        &CachedCooldown {
            until: until.timestamp_millis(),
            reason: reason.to_owned(),
        },
        &ttl,
    )
    .await
}

/// Clear the quota cooldown of `id`.
pub async fn clear(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<()> {
    clear_many(memorydb, &[id]).await
}

/// Clear the quota cooldown of every upstream in `ids`.
pub async fn clear_many(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
    let keys: Vec<String> = ids.iter().map(|id| cooldown_key(*id)).collect();
    cache::delete_many(memorydb, &keys).await
}

#[cfg(test)]
mod tests {
    use actix_cloud::chrono::Duration as ChronoDuration;
    use actix_cloud::memorydb::{MemoryDB, default::DefaultBackend};
    use actix_cloud::tokio;

    use super::*;

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    #[actix_cloud::tokio::test]
    async fn stores_and_clears_a_cooldown() {
        let memorydb = memory();
        let id = HyUuid::new();
        let until = Utc::now() + ChronoDuration::seconds(60);

        set_cooldown(&memorydb, id, until, "quota").await.unwrap();
        let state = get(&memorydb, id).await;
        assert_eq!(
            state.cooldown_until.map(|value| value.timestamp_millis()),
            Some(until.timestamp_millis())
        );
        assert_eq!(state.reason.as_deref(), Some("quota"));
        assert_eq!(
            cooldown_until(&memorydb, id, Utc::now())
                .await
                .map(|value| value.timestamp_millis()),
            Some(until.timestamp_millis())
        );

        clear(&memorydb, id).await.unwrap();
        assert_eq!(get(&memorydb, id).await, LimitState::default());
    }

    #[actix_cloud::tokio::test]
    async fn expired_or_past_cooldown_is_ignored() {
        let memorydb = memory();
        let id = HyUuid::new();
        assert_eq!(cooldown_until(&memorydb, id, Utc::now()).await, None);

        set_cooldown(
            &memorydb,
            id,
            Utc::now() - ChronoDuration::seconds(1),
            "quota",
        )
        .await
        .unwrap();
        assert_eq!(get(&memorydb, id).await, LimitState::default());
    }

    #[actix_cloud::tokio::test]
    async fn clear_many_clears_every_id() {
        let memorydb = memory();
        let ids = [HyUuid::new(), HyUuid::new()];
        for id in ids {
            set_cooldown(
                &memorydb,
                id,
                Utc::now() + ChronoDuration::seconds(60),
                "quota",
            )
            .await
            .unwrap();
        }
        clear_many(&memorydb, &ids).await.unwrap();
        for id in ids {
            assert_eq!(get(&memorydb, id).await, LimitState::default());
        }
    }
}
