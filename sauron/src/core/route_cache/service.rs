use std::{collections::HashSet, sync::Arc};

use actix_cloud::{memorydb::MemoryDB, tracing::warn};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::ConnectionTrait;

use crate::core::{
    cel::CelEngine,
    entity::{router_policies, upstream_llms},
    route_cache::repo::{Cached, Namespace, RouteCacheRepo},
    router_policy::service::RouterPolicyService,
    upstream_llm::service::{UpstreamLlmService, UpstreamLlmServiceError},
    virtual_key::service::{VirtualKeyService, VirtualKeyServiceError},
};

/// Read a cache entry, treating read and decode failures as misses.
async fn cached<T>(
    what: &str,
    read: impl std::future::Future<Output = Result<Option<T>>>,
) -> Option<T> {
    match read.await {
        Ok(value) => value,
        Err(err) => {
            warn!(
                cache = what,
                error = %err,
                "route cache read failed, treating as a miss"
            );
            None
        }
    }
}

/// Read the generation of `namespace`, or `None` when the cache is
/// unavailable; a failed read only skips the cache fill.
pub(super) async fn generation(memorydb: &Arc<dyn MemoryDB>, namespace: Namespace) -> Option<i64> {
    match RouteCacheRepo::generation(memorydb, namespace).await {
        Ok(generation) => Some(generation),
        Err(err) => {
            warn!(
                error = %err,
                "route cache generation read failed, skipping cache fill"
            );
            None
        }
    }
}

/// Run a cache fill, logging instead of failing the request on error.
pub(super) async fn fill(what: &str, fill: impl std::future::Future<Output = Result<()>>) {
    if let Err(err) = fill.await {
        warn!(
            cache = what,
            error = %err,
            "route cache fill failed, serving without cache"
        );
    }
}

/// Run a generation-guarded cache fill when the generation was read, logging
/// errors instead of failing the request.
pub(super) async fn fill_generation<F, Fut>(what: &str, generation: Option<i64>, make: F)
where
    F: FnOnce(i64) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    if let Some(generation) = generation {
        fill(what, make(generation)).await;
    }
}

pub struct RouteCacheService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
    memorydb: Arc<dyn MemoryDB>,
    cel: &'a CelEngine,
}

impl<'a, C> RouteCacheService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C, memorydb: Arc<dyn MemoryDB>, cel: &'a CelEngine) -> Self {
        Self { db, memorydb, cel }
    }

    /// Return the enabled policies authorized to `vkid` in priority order, or
    /// `None` when the key does not exist or is disabled.
    pub async fn snapshot(&self, vkid: HyUuid) -> Result<Option<Vec<router_policies::Model>>> {
        let Some(policy_ids) = self.vk_policy_ids(vkid).await? else {
            return Ok(None);
        };
        let mut policies = self.policies(&policy_ids).await?;
        policies.sort_by_key(|policy| policy.priority);
        Ok(Some(policies))
    }

    /// Return the enabled router policy `policy_id` when authorized to `vkid`.
    pub async fn authorized_policy(
        &self,
        vkid: HyUuid,
        policy_id: HyUuid,
    ) -> Result<Option<router_policies::Model>> {
        let Some(ids) = self.vk_policy_ids(vkid).await? else {
            return Ok(None);
        };
        if !ids.contains(&policy_id) {
            return Ok(None);
        }
        Ok(self.policies(&[policy_id]).await?.into_iter().next())
    }

    /// Load the authorized policy ids of `vkid`, or `None` when the key does
    /// not exist or is disabled.
    async fn vk_policy_ids(&self, vkid: HyUuid) -> Result<Option<Vec<HyUuid>>> {
        if let Some(ids) = cached(
            "virtual key policies",
            RouteCacheRepo::get_vk(&self.memorydb, vkid),
        )
        .await
        {
            return Ok(Some(ids));
        }
        let generation = generation(&self.memorydb, Namespace::Vk).await;
        // Both queries filter on the same key id, so run them concurrently.
        let service = VirtualKeyService::new(self.db);
        let (vkey, ids) = match actix_cloud::tokio::try_join!(
            service.get(vkid),
            service.router_policy_ids(vkid),
        ) {
            Ok(result) => result,
            Err(VirtualKeyServiceError::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !vkey.enable {
            return Ok(None);
        }
        fill_generation("virtual key policies", generation, |generation| {
            RouteCacheRepo::set_vk_checked(&self.memorydb, generation, vkid, &ids)
        })
        .await;
        Ok(Some(ids))
    }

    /// Load the enabled, compilable policies in `ids`. Missing, disabled and
    /// broken policies are cached negatively so they skip the database.
    async fn policies(&self, ids: &[HyUuid]) -> Result<Vec<router_policies::Model>> {
        let mut policies = Vec::with_capacity(ids.len());
        let mut missing = Vec::new();
        for id in ids {
            match cached(
                "router policy",
                RouteCacheRepo::get_policy(&self.memorydb, *id),
            )
            .await
            {
                Some(Cached::Value(policy)) => {
                    if policy.enable {
                        policies.push(policy);
                    }
                }
                Some(Cached::Absent) => {}
                None => missing.push(*id),
            }
        }
        if missing.is_empty() {
            return Ok(policies);
        }
        let generation = generation(&self.memorydb, Namespace::Policy).await;
        let found = RouterPolicyService::new(self.db)
            .find_many(&missing)
            .await?;
        let mut found_ids = HashSet::with_capacity(found.len());
        let mut usable = Vec::with_capacity(found.len());
        let mut absent = Vec::new();
        for policy in found {
            found_ids.insert(policy.id);
            if !policy.enable || !self.compile_policy(&policy).await {
                absent.push(policy.id);
                continue;
            }
            usable.push(policy);
        }
        // Ids that neither the cache nor the database returned do not exist.
        absent.extend(missing.iter().copied().filter(|id| !found_ids.contains(id)));
        if !usable.is_empty() {
            fill_generation("router policies", generation, |generation| {
                RouteCacheRepo::set_policies_checked(&self.memorydb, generation, &usable)
            })
            .await;
        }
        if !absent.is_empty() {
            fill_generation("absent router policies", generation, |generation| {
                RouteCacheRepo::set_policies_absent(&self.memorydb, generation, &absent)
            })
            .await;
        }
        policies.extend(usable);
        Ok(policies)
    }

    /// Whether `policy` compiles, recording a failure in its `last_error`.
    async fn compile_policy(&self, policy: &router_policies::Model) -> bool {
        if let Err(err) = self
            .cel
            .compile(&policy.condition)
            .and_then(|_| self.cel.compile(&policy.policy))
        {
            // A broken policy must not take down every other policy of the
            // key; record the reason and skip it.
            warn!(
                policy = %policy.name,
                error = %err,
                "router policy failed to compile, skipping"
            );
            let reason = err.to_string();
            if super::should_update_last_error(&policy.last_error, &Some(reason.clone()))
                && let Err(write_err) = RouterPolicyService::new(self.db)
                    .set_last_error(policy.id, Some(reason))
                    .await
            {
                warn!(
                    policy = %policy.name,
                    error = %write_err,
                    "failed to record router policy error"
                );
            }
            return false;
        }
        true
    }

    /// Load the enabled upstream with id `id`, or `None` when missing or
    /// disabled.
    pub async fn upstream_by_id(&self, id: HyUuid) -> Result<Option<upstream_llms::Model>> {
        match cached("upstream LLM", RouteCacheRepo::get_llm(&self.memorydb, id)).await {
            Some(Cached::Value(upstream)) => return Ok(upstream.enable.then_some(upstream)),
            Some(Cached::Absent) => return Ok(None),
            None => {}
        }
        let generation = generation(&self.memorydb, Namespace::Llm).await;
        match UpstreamLlmService::new(self.db).get(id).await {
            Ok(upstream) if upstream.enable => {
                fill_generation("upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_checked(&self.memorydb, generation, &upstream)
                })
                .await;
                Ok(Some(upstream))
            }
            Ok(upstream) => {
                // Cache disabled rows as values so routing can tell them apart
                // from missing names; `upstream_by_id` still filters them out.
                fill_generation("upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_checked(&self.memorydb, generation, &upstream)
                })
                .await;
                Ok(None)
            }
            Err(UpstreamLlmServiceError::NotFound) => {
                fill_generation("absent upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_absent(&self.memorydb, generation, id, None)
                })
                .await;
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Load the enabled upstream named `name`, or `None` when missing or
    /// disabled.
    pub async fn upstream_by_name(&self, name: &str) -> Result<Option<upstream_llms::Model>> {
        match cached(
            "upstream LLM name",
            RouteCacheRepo::get_llm_name(&self.memorydb, name),
        )
        .await
        {
            Some(Cached::Value(id)) => return self.upstream_by_id(id).await,
            Some(Cached::Absent) => return Ok(None),
            None => {}
        }
        let generation = generation(&self.memorydb, Namespace::Llm).await;
        match UpstreamLlmService::new(self.db).find_by_name(name).await? {
            Some(upstream) if upstream.enable => {
                fill_generation("upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_checked(&self.memorydb, generation, &upstream)
                })
                .await;
                Ok(Some(upstream))
            }
            Some(upstream) => {
                // Cache disabled rows as values so routing can tell them apart
                // from missing names; `upstream_by_id` still filters them out.
                fill_generation("upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_checked(&self.memorydb, generation, &upstream)
                })
                .await;
                Ok(None)
            }
            None => {
                fill_generation("absent upstream LLM name", generation, |generation| {
                    RouteCacheRepo::set_llm_name_absent(&self.memorydb, generation, name)
                })
                .await;
                Ok(None)
            }
        }
    }

    /// Load the upstream named `name` including disabled rows, or `None` when
    /// the name does not exist. Routing uses this to distinguish a disabled
    /// upstream from a missing one.
    pub async fn upstream_by_name_any(&self, name: &str) -> Result<Option<upstream_llms::Model>> {
        match cached(
            "upstream LLM name",
            RouteCacheRepo::get_llm_name(&self.memorydb, name),
        )
        .await
        {
            Some(Cached::Value(id)) => {
                match cached("upstream LLM", RouteCacheRepo::get_llm(&self.memorydb, id)).await {
                    Some(Cached::Value(upstream)) => return Ok(Some(upstream)),
                    Some(Cached::Absent) => return Ok(None),
                    None => {}
                }
            }
            Some(Cached::Absent) => return Ok(None),
            None => {}
        }
        let generation = generation(&self.memorydb, Namespace::Llm).await;
        match UpstreamLlmService::new(self.db).find_by_name(name).await? {
            Some(upstream) => {
                fill_generation("upstream LLM", generation, |generation| {
                    RouteCacheRepo::set_llm_checked(&self.memorydb, generation, &upstream)
                })
                .await;
                Ok(Some(upstream))
            }
            None => {
                fill_generation("absent upstream LLM name", generation, |generation| {
                    RouteCacheRepo::set_llm_name_absent(&self.memorydb, generation, name)
                })
                .await;
                Ok(None)
            }
        }
    }
}
