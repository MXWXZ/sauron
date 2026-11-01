use std::sync::Arc;

use actix_cloud::{anyhow::Result, memorydb::MemoryDB};
use actix_cloud_extra::HyUuid;
use serde::{Serialize, de::DeserializeOwned};

use crate::core::entity::{router_policies, upstream_llms};

/// Memory db key of a cached router policy.
fn policy_key(id: &HyUuid) -> String {
    format!("route:policy:{id}")
}

/// Memory db key of a cached upstream LLM.
fn llm_id_key(id: &HyUuid) -> String {
    format!("route:llm:id:{id}")
}

/// Memory db key of an upstream LLM name to id mapping.
fn llm_name_key(name: &str) -> String {
    format!("route:llm:name:{name}")
}

/// Memory db key of a virtual key's authorized policy ids.
fn vk_key(id: &HyUuid) -> String {
    format!("route:vk:{id}")
}

pub(super) struct RouteCacheRepo;

impl RouteCacheRepo {
    /// Get the JSON value of `key`, or `None` on a cache miss.
    async fn get_json<T>(memorydb: &Arc<dyn MemoryDB>, key: &str) -> Result<Option<T>>
    where
        T: DeserializeOwned,
    {
        let Some(data) = memorydb.get(key).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&data)?))
    }

    /// Cache `value` as JSON under `key`.
    async fn set_json<T>(memorydb: &Arc<dyn MemoryDB>, key: &str, value: &T) -> Result<()>
    where
        T: Serialize + ?Sized,
    {
        let data = serde_json::to_string(value)?;
        memorydb.set(key, &data).await
    }

    /// Delete `key`.
    async fn delete(memorydb: &Arc<dyn MemoryDB>, key: &str) -> Result<()> {
        memorydb.del(key).await.map(|_| ())
    }

    /// Delete every key in `keys`. Empty lists are a no-op.
    async fn delete_many(memorydb: &Arc<dyn MemoryDB>, keys: &[String]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        memorydb.dels(keys).await.map(|_| ())
    }

    /// Get the cached router policy `id`, or `None` on a cache miss.
    pub async fn get_policy(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<router_policies::Model>> {
        Self::get_json(memorydb, &policy_key(&id)).await
    }

    /// Cache router policy `policy`.
    pub async fn set_policy(
        memorydb: &Arc<dyn MemoryDB>,
        policy: &router_policies::Model,
    ) -> Result<()> {
        Self::set_json(memorydb, &policy_key(&policy.id), policy).await
    }

    /// Drop the cached router policies `ids`.
    pub async fn delete_policies(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
        let keys = ids.iter().map(policy_key).collect::<Vec<_>>();
        Self::delete_many(memorydb, &keys).await
    }

    /// Get the cached upstream LLM `id`, or `None` on a cache miss.
    pub async fn get_llm(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<upstream_llms::Model>> {
        Self::get_json(memorydb, &llm_id_key(&id)).await
    }

    /// Cache upstream LLM `llm`.
    pub async fn set_llm(memorydb: &Arc<dyn MemoryDB>, llm: &upstream_llms::Model) -> Result<()> {
        Self::set_json(memorydb, &llm_id_key(&llm.id), llm).await
    }

    /// Drop the cached upstream LLMs `ids` and their `names`.
    pub async fn delete_llms_and_names(
        memorydb: &Arc<dyn MemoryDB>,
        ids: &[HyUuid],
        names: &[String],
    ) -> Result<()> {
        let mut keys = ids.iter().map(llm_id_key).collect::<Vec<_>>();
        keys.extend(names.iter().map(|name| llm_name_key(name)));
        Self::delete_many(memorydb, &keys).await
    }

    /// Get the id mapped to upstream LLM `name`, or `None` on a cache miss.
    pub async fn get_llm_name(memorydb: &Arc<dyn MemoryDB>, name: &str) -> Result<Option<HyUuid>> {
        Self::get_json(memorydb, &llm_name_key(name)).await
    }

    /// Cache the id mapped to upstream LLM `name`.
    pub async fn set_llm_name(memorydb: &Arc<dyn MemoryDB>, name: &str, id: HyUuid) -> Result<()> {
        Self::set_json(memorydb, &llm_name_key(name), &id).await
    }

    /// Drop the cached name mappings of upstream LLMs `names`.
    pub async fn delete_llm_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
        let keys = names
            .iter()
            .map(|name| llm_name_key(name))
            .collect::<Vec<_>>();
        Self::delete_many(memorydb, &keys).await
    }

    /// Get the authorized policy ids of virtual key `id`, or `None` on a
    /// cache miss.
    pub async fn get_vk(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<Option<Vec<HyUuid>>> {
        Self::get_json(memorydb, &vk_key(&id)).await
    }

    /// Cache the authorized policy ids of virtual key `id`.
    pub async fn set_vk(memorydb: &Arc<dyn MemoryDB>, id: HyUuid, ids: &[HyUuid]) -> Result<()> {
        Self::set_json(memorydb, &vk_key(&id), ids).await
    }

    /// Drop the cached authorized policy ids of virtual key `id`.
    pub async fn delete_vk(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<()> {
        Self::delete(memorydb, &vk_key(&id)).await
    }
}
