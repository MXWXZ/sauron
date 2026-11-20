use std::sync::Arc;

use actix_cloud::memorydb::MemoryDB;
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::ConnectionTrait;

use crate::core::{
    cel::CelEngine,
    entity::{router_policies, upstream_llms},
    route_cache::repo::RouteCacheRepo,
    router_policy::service::{RouterPolicyService, RouterPolicyServiceError},
    upstream_llm::service::{UpstreamLlmService, UpstreamLlmServiceError},
    virtual_key::service::{VirtualKeyService, VirtualKeyServiceError},
};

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

    /// Return the enabled policies authorized to virtual key `vkid`, in
    /// priority order, or `None` when the key does not exist or is disabled.
    pub async fn snapshot(&self, vkid: HyUuid) -> Result<Option<Vec<router_policies::Model>>> {
        let Some(policy_ids) = self.vk_policy_ids(vkid).await? else {
            return Ok(None);
        };
        let mut policies = Vec::with_capacity(policy_ids.len());
        for policy_id in policy_ids {
            if let Some(policy) = self.policy(policy_id).await? {
                policies.push(policy);
            }
        }
        policies.sort_by_key(|policy| policy.priority);
        Ok(Some(policies))
    }

    /// Load the authorized policy ids of virtual key `vkid`, or `None` when
    /// the key does not exist or is disabled.
    async fn vk_policy_ids(&self, vkid: HyUuid) -> Result<Option<Vec<HyUuid>>> {
        if let Some(ids) = RouteCacheRepo::get_vk(&self.memorydb, vkid).await? {
            return Ok(Some(ids));
        }
        match VirtualKeyService::new(self.db).get(vkid).await {
            Ok(vkey) if vkey.enable => {}
            Ok(_) | Err(VirtualKeyServiceError::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let ids = VirtualKeyService::new(self.db)
            .router_policy_ids(vkid)
            .await?;
        RouteCacheRepo::set_vk(&self.memorydb, vkid, &ids).await?;
        Ok(Some(ids))
    }

    /// Load the enabled router policy `id`, or `None` when it does not exist
    /// or is disabled.
    async fn policy(&self, id: HyUuid) -> Result<Option<router_policies::Model>> {
        if let Some(policy) = RouteCacheRepo::get_policy(&self.memorydb, id).await? {
            return Ok(Some(policy));
        }
        let policy = match RouterPolicyService::new(self.db).get(id).await {
            Ok(policy) if policy.enable => policy,
            Ok(_) | Err(RouterPolicyServiceError::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        self.cel.compile(&policy.condition)?;
        self.cel.compile(&policy.policy)?;
        RouteCacheRepo::set_policy(&self.memorydb, &policy).await?;
        Ok(Some(policy))
    }

    /// Load the enabled upstream LLM with id `id`, or `None` when it does not
    /// exist or is disabled.
    pub async fn upstream_by_id(&self, id: HyUuid) -> Result<Option<upstream_llms::Model>> {
        if let Some(upstream) = RouteCacheRepo::get_llm(&self.memorydb, id).await? {
            return Ok(Some(upstream));
        }
        let upstream = match UpstreamLlmService::new(self.db).get(id).await {
            Ok(upstream) if upstream.enable => upstream,
            Ok(_) | Err(UpstreamLlmServiceError::NotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        Ok(Some(self.cache_upstream(upstream).await?))
    }

    /// Load the enabled upstream LLM named `name`, or `None` when it does not
    /// exist or is disabled.
    pub async fn upstream_by_name(&self, name: &str) -> Result<Option<upstream_llms::Model>> {
        if let Some(id) = RouteCacheRepo::get_llm_name(&self.memorydb, name).await? {
            return self.upstream_by_id(id).await;
        }
        let Some(upstream) = UpstreamLlmService::new(self.db)
            .find_by_name(name)
            .await?
            .filter(|upstream| upstream.enable)
        else {
            return Ok(None);
        };
        Ok(Some(self.cache_upstream(upstream).await?))
    }

    /// Cache `upstream` under its id and name.
    async fn cache_upstream(&self, upstream: upstream_llms::Model) -> Result<upstream_llms::Model> {
        RouteCacheRepo::set_llm(&self.memorydb, &upstream).await?;
        RouteCacheRepo::set_llm_name(&self.memorydb, &upstream.name, upstream.id).await?;
        Ok(upstream)
    }
}
