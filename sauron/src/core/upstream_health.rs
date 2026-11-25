//! Transient per-upstream failure and cooldown state.
//!
//! The failure counter and cooldown deadline are deliberately kept only in the
//! shared memory database (process memory or Redis), not in PostgreSQL. Config
//! (`max_retry`, `max_cooldown`) is persisted on the upstream row; the runtime
//! breaker state is allowed to be lost on a restart or cache flush.

use std::{sync::Arc, time::Duration};

use actix_cloud::{
    chrono::{DateTime, Duration as ChronoDuration, Utc},
    memorydb::MemoryDB,
    tokio,
    tracing::warn,
};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use serde::Serialize;

use crate::core::cache;

/// Base cooldown, in seconds, for the first failure beyond `max_retry`.
const COOLDOWN_BASE_SECS: u64 = 10;

/// Transient breaker state of one upstream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UpstreamHealth {
    /// Consecutive failed upstream requests since the last success.
    pub failure_count: i32,
    /// When the current cooldown ends; `None` when the upstream is selectable.
    pub cooldown_until: Option<DateTime<Utc>>,
}

fn failure_key(id: HyUuid) -> String {
    format!("upstream:health:{id}:failures")
}

fn cooldown_key(id: HyUuid) -> String {
    format!("upstream:health:{id}:cooldown")
}

fn clamp_failure_count(count: i64) -> i32 {
    count.clamp(0, i64::from(i32::MAX)) as i32
}

/// Cooldown in seconds after `failure_count` consecutive upstream failures.
///
/// Return `None` while the count is within `max_retry`. Beyond it, the first
/// cooldown is 10 seconds and each further failure doubles it, capped at
/// `max_cooldown`.
fn cooldown_secs(max_retry: i32, max_cooldown: i32, failure_count: i32) -> Option<u64> {
    if failure_count <= max_retry {
        return None;
    }
    let exponent = (failure_count - max_retry - 1) as u32;
    let secs = COOLDOWN_BASE_SECS.saturating_mul(2u64.saturating_pow(exponent));
    let cap = max_cooldown.max(1) as u64;
    Some(secs.min(cap))
}

/// Read the current breaker state, falling back to the default on cache errors.
pub async fn get(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> UpstreamHealth {
    let now = Utc::now();
    let failure_key = failure_key(id);
    let (failure, cooldown_until) = tokio::join!(
        memorydb.get(&failure_key),
        cooldown_until(memorydb, id, now),
    );
    let failure_count = match failure {
        Ok(value) => value
            .and_then(|value| value.parse::<i64>().ok())
            .map_or(0, clamp_failure_count),
        Err(err) => {
            warn!(upstream_id = %id, error = %err, "failed to read upstream failure count");
            0
        }
    };
    UpstreamHealth {
        failure_count,
        cooldown_until,
    }
}

/// Read the active cooldown deadline for `id`, or `None` when selectable.
pub async fn cooldown_until(
    memorydb: &Arc<dyn MemoryDB>,
    id: HyUuid,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    match memorydb.get(&cooldown_key(id)).await {
        Ok(value) => value
            .and_then(|value| value.parse::<i64>().ok())
            .and_then(DateTime::from_timestamp_millis)
            .filter(|until| *until > now),
        Err(err) => {
            warn!(upstream_id = %id, error = %err, "failed to read upstream cooldown");
            None
        }
    }
}

/// Record one failed upstream request and enter or extend the cooldown when the
/// failure count exceeds `max_retry`.
pub async fn record_failure(
    memorydb: &Arc<dyn MemoryDB>,
    id: HyUuid,
    max_retry: i32,
    max_cooldown: i32,
) -> Result<UpstreamHealth> {
    let count = memorydb
        .incr(&failure_key(id))
        .await
        .map_err(anyhow::Error::from)?;
    let failure_count = clamp_failure_count(count);
    let cooldown_until = match cooldown_secs(max_retry, max_cooldown, failure_count) {
        Some(secs) => {
            let until = Utc::now() + ChronoDuration::seconds(secs as i64);
            memorydb
                .set_ex(
                    &cooldown_key(id),
                    &until.timestamp_millis().to_string(),
                    &Duration::from_secs(secs),
                )
                .await
                .map_err(anyhow::Error::from)?;
            Some(until)
        }
        None => None,
    };
    Ok(UpstreamHealth {
        failure_count,
        cooldown_until,
    })
}

/// Clear the breaker state of `id`.
pub async fn reset(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<()> {
    reset_many(memorydb, &[id]).await
}

/// Clear the breaker state of every upstream in `ids`.
pub async fn reset_many(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
    let keys: Vec<String> = ids
        .iter()
        .flat_map(|id| [failure_key(*id), cooldown_key(*id)])
        .collect();
    cache::delete_many(memorydb, &keys).await
}

#[cfg(test)]
mod tests {
    use actix_cloud::memorydb::{MemoryDB, default::DefaultBackend};
    use actix_cloud::tokio;

    use super::*;

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    #[test]
    fn cooldown_starts_after_threshold_and_doubles() {
        assert_eq!(cooldown_secs(3, 600, 0), None);
        assert_eq!(cooldown_secs(3, 600, 3), None);
        assert_eq!(cooldown_secs(3, 600, 4), Some(10));
        assert_eq!(cooldown_secs(3, 600, 5), Some(20));
        assert_eq!(cooldown_secs(3, 600, 6), Some(40));
        assert_eq!(cooldown_secs(0, 600, 1), Some(10));
    }

    #[test]
    fn cooldown_is_capped() {
        assert_eq!(cooldown_secs(3, 25, 4), Some(10));
        assert_eq!(cooldown_secs(3, 25, 6), Some(25));
        assert_eq!(cooldown_secs(3, 25, i32::MAX), Some(25));
    }

    #[actix_cloud::tokio::test]
    async fn records_failures_and_resets() {
        let memorydb = memory();
        let id = HyUuid::new();

        let health = record_failure(&memorydb, id, 1, 100).await.unwrap();
        assert_eq!(health.failure_count, 1);
        assert_eq!(health.cooldown_until, None);

        let health = record_failure(&memorydb, id, 1, 100).await.unwrap();
        assert_eq!(health.failure_count, 2);
        assert!(health.cooldown_until.is_some());
        assert!(get(&memorydb, id).await.cooldown_until.is_some());

        reset(&memorydb, id).await.unwrap();
        assert_eq!(get(&memorydb, id).await, UpstreamHealth::default());
    }

    #[actix_cloud::tokio::test]
    async fn expired_or_missing_cooldown_is_unavailable() {
        let memorydb = memory();
        let id = HyUuid::new();
        assert!(cooldown_until(&memorydb, id, Utc::now()).await.is_none());

        let past = Utc::now() - ChronoDuration::seconds(1);
        memorydb
            .set_ex(
                &cooldown_key(id),
                &past.timestamp_millis().to_string(),
                &Duration::from_secs(60),
            )
            .await
            .unwrap();
        assert!(cooldown_until(&memorydb, id, Utc::now()).await.is_none());
    }

    #[actix_cloud::tokio::test]
    async fn reset_many_clears_every_id() {
        let memorydb = memory();
        let ids = [HyUuid::new(), HyUuid::new()];
        for &id in &ids {
            record_failure(&memorydb, id, 0, 100).await.unwrap();
        }
        reset_many(&memorydb, &ids).await.unwrap();
        for &id in &ids {
            assert_eq!(get(&memorydb, id).await, UpstreamHealth::default());
        }
    }
}
