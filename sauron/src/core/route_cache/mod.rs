use std::sync::Arc;

use actix_cloud::memorydb::MemoryDB;
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::ConnectionTrait;

use crate::core::{
    LAST_ERROR_UNKNOWN,
    entity::{router_policies, upstream_llms},
    router_policy::service::RouterPolicyService,
    upstream_health,
    upstream_llm::service::UpstreamLlmService,
    upstream_mcp::service::UpstreamMcpService,
};

mod repo;
pub mod service;

/// Whether `error` should replace `current`. `None` only clears an existing
/// value; `Some` records the first error, replacing `NULL` or `"Unknown"`.
pub(crate) fn should_update_last_error(current: &Option<String>, error: &Option<String>) -> bool {
    match error {
        Some(_) => current.is_none() || current.as_deref() == Some(LAST_ERROR_UNKNOWN),
        None => current.is_some(),
    }
}

/// Record policy routing `error`, or clear it on success, refreshing the cached
/// policy with the updated row.
pub async fn set_policy_last_error<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
    policy: &mut router_policies::Model,
    error: Option<String>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    if !should_update_last_error(&policy.last_error, &error) {
        return Ok(());
    }
    // Read the generation before the database write: the row returned by the
    // update is only cached when no invalidation happened since.
    let generation = service::generation(memorydb, repo::Namespace::Policy).await;
    // Cache the row returned by the database rather than the model read
    // before the write, so a concurrent update is never overwritten with
    // stale configuration.
    *policy = RouterPolicyService::new(db)
        .set_last_error(policy.id, error)
        .await?;
    if !policy.enable {
        // The policy was disabled concurrently: never leave a disabled
        // policy in the cache.
        service::fill(
            "disabled router policy",
            repo::RouteCacheRepo::delete_policies(memorydb, &[policy.id]),
        )
        .await;
        return Ok(());
    }
    service::fill_generation("router policy", generation, |generation| {
        repo::RouteCacheRepo::set_policy_checked(memorydb, generation, policy)
    })
    .await;
    Ok(())
}

/// Outcome of one gateway attempt against an upstream.
#[derive(Debug)]
pub enum UpstreamAttempt {
    /// The upstream answered successfully.
    Success,
    /// The upstream request failed; counted towards the breaker threshold.
    Failure { error: String },
    /// The upstream rejected the request as invalid (HTTP 400); recorded in
    /// `last_error` but not counted against the upstream.
    ClientError { error: String },
    /// The client dropped the response before completion; recorded in
    /// `last_error` but not counted against the upstream.
    ClientDisconnect { error: String },
}

/// Record `attempt`: the cache-only breaker state and `last_error`. Both
/// updates are attempted; the first error is returned.
pub async fn record_upstream_attempt<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
    upstream: &mut upstream_llms::Model,
    attempt: UpstreamAttempt,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let id = upstream.id;
    let max_retry = upstream.max_retry;
    let max_cooldown = upstream.max_cooldown;
    // The route snapshot can predate failures recorded by earlier attempts of
    // the same request, so a success must not rely on its `last_error`: read the
    // current cached row instead and always clear the cache-only breaker state.
    let success = matches!(&attempt, UpstreamAttempt::Success);
    if success
        && let Ok(Some(repo::Cached::Value(current))) =
            repo::RouteCacheRepo::get_llm(memorydb, id).await
    {
        upstream.last_error = current.last_error;
    }
    let (error, health_result) = match attempt {
        UpstreamAttempt::Success => (None, upstream_health::reset(memorydb, id).await),
        UpstreamAttempt::Failure { error } => (
            Some(error),
            upstream_health::record_failure(memorydb, id, max_retry, max_cooldown)
                .await
                .map(|_| ()),
        ),
        UpstreamAttempt::ClientError { error } | UpstreamAttempt::ClientDisconnect { error } => {
            (Some(error), Ok(()))
        }
    };
    let last_error_result = set_upstream_last_error(db, memorydb, upstream, error).await;
    health_result?;
    last_error_result
}

/// Record an upstream request `error`, or clear it on success, refreshing the
/// cached upstream with the updated row.
async fn set_upstream_last_error<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
    upstream: &mut upstream_llms::Model,
    error: Option<String>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    if !should_update_last_error(&upstream.last_error, &error) {
        return Ok(());
    }
    // Read the generation before the database write: the row returned by the
    // update is only cached when no invalidation happened since.
    let generation = service::generation(memorydb, repo::Namespace::Llm).await;
    // Cache the row returned by the database rather than the model read
    // before the write, so a concurrent update is never overwritten with
    // stale configuration.
    *upstream = UpstreamLlmService::new(db)
        .set_last_error(upstream.id, error)
        .await?;
    if !upstream.enable {
        // The upstream was disabled concurrently: never leave a disabled
        // upstream in the cache.
        service::fill(
            "disabled upstream LLM",
            repo::RouteCacheRepo::delete_llms_and_names(
                memorydb,
                &[upstream.id],
                std::slice::from_ref(&upstream.name),
            ),
        )
        .await;
        return Ok(());
    }
    service::fill_generation("upstream LLM", generation, |generation| {
        repo::RouteCacheRepo::set_llm_checked(memorydb, generation, upstream)
    })
    .await;
    Ok(())
}

/// Bump the generation of `namespace`, then run the targeted delete. The bump
/// happens before the delete so an in-flight stale fill is dropped; both
/// operations are attempted, and the bump error is returned first.
async fn invalidate(
    memorydb: &Arc<dyn MemoryDB>,
    namespace: repo::Namespace,
    delete: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    let bumped = repo::RouteCacheRepo::bump_generation(memorydb, namespace).await;
    let deleted = delete.await;
    bumped?;
    deleted
}

pub async fn invalidate_vk(memorydb: &Arc<dyn MemoryDB>, vkid: HyUuid) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::Vk,
        repo::RouteCacheRepo::delete_vk(memorydb, vkid),
    )
    .await
}

pub async fn invalidate_vks(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    invalidate(
        memorydb,
        repo::Namespace::Vk,
        repo::RouteCacheRepo::delete_vks(memorydb, ids),
    )
    .await
}

pub async fn invalidate_policies(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::Policy,
        repo::RouteCacheRepo::delete_policies(memorydb, ids),
    )
    .await
}

pub async fn invalidate_llms(
    memorydb: &Arc<dyn MemoryDB>,
    ids: &[HyUuid],
    names: &[String],
) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::Llm,
        repo::RouteCacheRepo::delete_llms_and_names(memorydb, ids, names),
    )
    .await
}

pub async fn invalidate_llm_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::Llm,
        repo::RouteCacheRepo::delete_llm_names(memorydb, names),
    )
    .await
}

pub async fn invalidate_mcp_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::Mcp,
        repo::RouteCacheRepo::delete_mcp_names(memorydb, names),
    )
    .await
}

pub async fn invalidate_mcp_tools(memorydb: &Arc<dyn MemoryDB>) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::McpTools,
        repo::RouteCacheRepo::delete_all_mcp_tools(memorydb),
    )
    .await
}

pub async fn invalidate_mcp_tools_for(
    memorydb: &Arc<dyn MemoryDB>,
    vkid: HyUuid,
    upstream_ids: &[HyUuid],
) -> Result<()> {
    invalidate(
        memorydb,
        repo::Namespace::McpTools,
        repo::RouteCacheRepo::delete_mcp_tools(memorydb, vkid, upstream_ids),
    )
    .await
}

/// Record the first forwarding error, or clear the previous one on success,
/// refreshing the cached upstream MCP row. The database update is conditional
/// so concurrent attempts do not duplicate the same transition.
pub async fn set_mcp_last_error<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    error: Option<String>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let generation = service::generation(memorydb, repo::Namespace::Mcp).await;
    let service = UpstreamMcpService::new(db);
    let updated = match error {
        Some(error) => service.set_first_error(upstream_id, error).await?,
        None => service.clear_error(upstream_id).await?,
    };
    let Some(updated) = updated else {
        return Ok(());
    };
    service::fill_generation("upstream MCP", generation, |generation| {
        repo::RouteCacheRepo::set_mcp_checked(memorydb, generation, &updated)
    })
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::should_update_last_error;
    use crate::core::LAST_ERROR_UNKNOWN;

    fn value(error: &str) -> Option<String> {
        Some(error.to_owned())
    }

    #[test]
    fn updates_only_on_a_state_transition() {
        assert!(should_update_last_error(&None, &value("error")));
        assert!(should_update_last_error(&value("error"), &None));
        assert!(!should_update_last_error(&None, &None));
        assert!(!should_update_last_error(
            &value("error"),
            &value("new error")
        ));
        assert!(should_update_last_error(
            &value(LAST_ERROR_UNKNOWN),
            &value("error")
        ));
    }
}
