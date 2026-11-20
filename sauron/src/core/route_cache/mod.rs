use std::sync::Arc;

use actix_cloud::memorydb::MemoryDB;
use actix_cloud_extra::HyUuid;
use anyhow::Result;

mod repo;
pub mod service;

/// Drop the cached authorization ids of virtual key `vkid`.
pub async fn invalidate_vk(memorydb: &Arc<dyn MemoryDB>, vkid: HyUuid) -> Result<()> {
    repo::RouteCacheRepo::delete_vk(memorydb, vkid).await
}

/// Drop the cached data of router policies `ids`.
pub async fn invalidate_policies(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
    repo::RouteCacheRepo::delete_policies(memorydb, ids).await
}

/// Drop the cached data of upstream LLMs `ids` and their `names`.
pub async fn invalidate_llms(
    memorydb: &Arc<dyn MemoryDB>,
    ids: &[HyUuid],
    names: &[String],
) -> Result<()> {
    repo::RouteCacheRepo::delete_llms_and_names(memorydb, ids, names).await
}

/// Drop the cached name mappings of upstream LLMs `names`.
pub async fn invalidate_llm_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
    repo::RouteCacheRepo::delete_llm_names(memorydb, names).await
}
