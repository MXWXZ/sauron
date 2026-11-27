use std::{collections::BTreeSet, sync::Arc};

use actix_cloud::memorydb::MemoryDB;
use actix_cloud_extra::HyUuid;
use anyhow::{Result, anyhow};
use serde::{Serialize, de::DeserializeOwned};

use crate::core::{
    cache,
    entity::{router_policies, upstream_llms, upstream_mcps},
};

fn policy_key(id: &HyUuid) -> String {
    format!("route:policy:{id}")
}

fn llm_id_key(id: &HyUuid) -> String {
    format!("route:llm:id:{id}")
}

fn llm_name_key(name: &str) -> String {
    format!("route:llm:name:{name}")
}

fn vk_key(id: &HyUuid) -> String {
    format!("route:vk:{id}")
}

fn mcp_name_key(name: &str) -> String {
    format!("route:mcp:data:name:{name}")
}

const MCP_TOOLS_PREFIX: &str = "route:mcp-tools:";

fn mcp_tools_key(vkid: HyUuid, upstream_id: HyUuid) -> String {
    format!("{MCP_TOOLS_PREFIX}{vkid}:{upstream_id}")
}

const POLICY_GEN_KEY: &str = "route:gen:policy";
const LLM_GEN_KEY: &str = "route:gen:llm";
const VK_GEN_KEY: &str = "route:gen:vk";
const MCP_GEN_KEY: &str = "route:gen:mcp";
const MCP_TOOLS_GEN_KEY: &str = "route:gen:mcp-tools";

/// Route cache namespaces, each guarded by its own generation counter.
#[derive(Clone, Copy)]
pub(super) enum Namespace {
    Policy,
    Llm,
    Vk,
    Mcp,
    McpTools,
}

impl Namespace {
    /// Memory db key of the generation counter.
    fn generation_key(self) -> &'static str {
        match self {
            Self::Policy => POLICY_GEN_KEY,
            Self::Llm => LLM_GEN_KEY,
            Self::Vk => VK_GEN_KEY,
            Self::Mcp => MCP_GEN_KEY,
            Self::McpTools => MCP_TOOLS_GEN_KEY,
        }
    }
}

/// A cached lookup result: either the value itself or a negative marker for
/// a missing row.
pub(super) enum Cached<T> {
    Value(T),
    Absent,
}

/// Raw JSON stored for a negative cache entry.
///
/// No cached value type serializes to `null`, so the marker is unambiguous.
const ABSENT_MARKER: &str = "null";

pub(super) struct RouteCacheRepo;

impl RouteCacheRepo {
    /// Read the current generation of `namespace`; `0` when never bumped.
    pub async fn generation(memorydb: &Arc<dyn MemoryDB>, namespace: Namespace) -> Result<i64> {
        let Some(value) = memorydb.get(namespace.generation_key()).await? else {
            return Ok(0);
        };
        value
            .parse()
            .map_err(|_| anyhow!("invalid route cache generation: {value:?}"))
    }

    /// Bump the generation of `namespace`: a filler that read the old value
    /// drops the entry it cached afterwards, so a stale read is never cached.
    pub async fn bump_generation(memorydb: &Arc<dyn MemoryDB>, namespace: Namespace) -> Result<()> {
        memorydb
            .incr(namespace.generation_key())
            .await
            .map(|_| ())
            .map_err(anyhow::Error::from)
    }

    /// Cache `value` under `keys` unless the generation changed; delete the
    /// keys when it did.
    async fn set_many_checked<T>(
        memorydb: &Arc<dyn MemoryDB>,
        namespace: Namespace,
        generation: i64,
        keys: &[String],
        value: &T,
    ) -> Result<()>
    where
        T: Serialize + ?Sized,
    {
        for key in keys {
            cache::set_json(memorydb, key, value).await?;
        }
        Self::check_generation(memorydb, namespace, generation, keys).await
    }

    /// Cache the absence marker under `keys` unless the generation changed;
    /// delete the keys when it did.
    async fn set_absent_checked(
        memorydb: &Arc<dyn MemoryDB>,
        namespace: Namespace,
        generation: i64,
        keys: &[String],
    ) -> Result<()> {
        for key in keys {
            memorydb
                .set(key, ABSENT_MARKER)
                .await
                .map_err(anyhow::Error::from)?;
        }
        Self::check_generation(memorydb, namespace, generation, keys).await
    }

    /// Delete `keys` when the generation moved since `generation` was read.
    async fn check_generation(
        memorydb: &Arc<dyn MemoryDB>,
        namespace: Namespace,
        generation: i64,
        keys: &[String],
    ) -> Result<()> {
        if Self::generation(memorydb, namespace).await? != generation {
            cache::delete_many(memorydb, keys).await?;
        }
        Ok(())
    }

    async fn get_entry<T>(memorydb: &Arc<dyn MemoryDB>, key: &str) -> Result<Option<Cached<T>>>
    where
        T: DeserializeOwned,
    {
        let Some(data) = memorydb.get(key).await? else {
            return Ok(None);
        };
        if data == ABSENT_MARKER {
            return Ok(Some(Cached::Absent));
        }
        Ok(Some(Cached::Value(serde_json::from_str(&data)?)))
    }

    pub async fn get_policy(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<Cached<router_policies::Model>>> {
        Self::get_entry(memorydb, &policy_key(&id)).await
    }

    pub async fn set_policy_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        policy: &router_policies::Model,
    ) -> Result<()> {
        Self::set_many_checked(
            memorydb,
            Namespace::Policy,
            generation,
            &[policy_key(&policy.id)],
            policy,
        )
        .await
    }

    pub async fn set_policies_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        policies: &[router_policies::Model],
    ) -> Result<()> {
        let keys = policies
            .iter()
            .map(|policy| policy_key(&policy.id))
            .collect::<Vec<_>>();
        for (key, policy) in keys.iter().zip(policies) {
            cache::set_json(memorydb, key, policy).await?;
        }
        Self::check_generation(memorydb, Namespace::Policy, generation, &keys).await
    }

    pub async fn set_policies_absent(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        ids: &[HyUuid],
    ) -> Result<()> {
        let keys = ids.iter().map(policy_key).collect::<Vec<_>>();
        Self::set_absent_checked(memorydb, Namespace::Policy, generation, &keys).await
    }

    pub async fn delete_policies(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
        let keys = ids.iter().map(policy_key).collect::<Vec<_>>();
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn get_llm(
        memorydb: &Arc<dyn MemoryDB>,
        id: HyUuid,
    ) -> Result<Option<Cached<upstream_llms::Model>>> {
        Self::get_entry(memorydb, &llm_id_key(&id)).await
    }

    pub async fn set_llm_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        llm: &upstream_llms::Model,
    ) -> Result<()> {
        let id_key = llm_id_key(&llm.id);
        let name_key = llm_name_key(&llm.name);
        cache::set_json(memorydb, &id_key, llm).await?;
        cache::set_json(memorydb, &name_key, &llm.id).await?;
        Self::check_generation(memorydb, Namespace::Llm, generation, &[id_key, name_key]).await
    }

    pub async fn set_llm_absent(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        id: HyUuid,
        name: Option<&str>,
    ) -> Result<()> {
        let mut keys = vec![llm_id_key(&id)];
        if let Some(name) = name {
            keys.push(llm_name_key(name));
        }
        Self::set_absent_checked(memorydb, Namespace::Llm, generation, &keys).await
    }

    pub async fn set_llm_name_absent(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        name: &str,
    ) -> Result<()> {
        Self::set_absent_checked(memorydb, Namespace::Llm, generation, &[llm_name_key(name)]).await
    }

    pub async fn delete_llms_and_names(
        memorydb: &Arc<dyn MemoryDB>,
        ids: &[HyUuid],
        names: &[String],
    ) -> Result<()> {
        let mut keys = ids.iter().map(llm_id_key).collect::<Vec<_>>();
        keys.extend(names.iter().map(|name| llm_name_key(name)));
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn get_llm_name(
        memorydb: &Arc<dyn MemoryDB>,
        name: &str,
    ) -> Result<Option<Cached<HyUuid>>> {
        Self::get_entry(memorydb, &llm_name_key(name)).await
    }

    pub async fn delete_llm_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
        let keys = names
            .iter()
            .map(|name| llm_name_key(name))
            .collect::<Vec<_>>();
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn get_mcp(
        memorydb: &Arc<dyn MemoryDB>,
        name: &str,
    ) -> Result<Option<Cached<upstream_mcps::Model>>> {
        Self::get_entry(memorydb, &mcp_name_key(name)).await
    }

    pub async fn set_mcp_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        mcp: &upstream_mcps::Model,
    ) -> Result<()> {
        Self::set_many_checked(
            memorydb,
            Namespace::Mcp,
            generation,
            &[mcp_name_key(&mcp.name)],
            mcp,
        )
        .await
    }

    pub async fn set_mcp_absent(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        name: &str,
    ) -> Result<()> {
        Self::set_absent_checked(memorydb, Namespace::Mcp, generation, &[mcp_name_key(name)]).await
    }

    pub async fn delete_mcp_names(memorydb: &Arc<dyn MemoryDB>, names: &[String]) -> Result<()> {
        let keys = names
            .iter()
            .map(|name| mcp_name_key(name))
            .collect::<Vec<_>>();
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn get_mcp_tools(
        memorydb: &Arc<dyn MemoryDB>,
        vkid: HyUuid,
        upstream_id: HyUuid,
    ) -> Result<Option<BTreeSet<String>>> {
        cache::get_json(memorydb, &mcp_tools_key(vkid, upstream_id)).await
    }

    pub async fn set_mcp_tools_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        vkid: HyUuid,
        upstream_id: HyUuid,
        tools: &BTreeSet<String>,
    ) -> Result<()> {
        Self::set_many_checked(
            memorydb,
            Namespace::McpTools,
            generation,
            &[mcp_tools_key(vkid, upstream_id)],
            tools,
        )
        .await
    }

    pub async fn delete_mcp_tools(
        memorydb: &Arc<dyn MemoryDB>,
        vkid: HyUuid,
        upstream_ids: &[HyUuid],
    ) -> Result<()> {
        let keys = upstream_ids
            .iter()
            .map(|upstream_id| mcp_tools_key(vkid, *upstream_id))
            .collect::<Vec<_>>();
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn delete_all_mcp_tools(memorydb: &Arc<dyn MemoryDB>) -> Result<()> {
        let keys = memorydb.keys(&format!("{MCP_TOOLS_PREFIX}*")).await?;
        cache::delete_many(memorydb, &keys).await
    }

    pub async fn get_vk(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<Option<Vec<HyUuid>>> {
        cache::get_json(memorydb, &vk_key(&id)).await
    }

    pub async fn set_vk_checked(
        memorydb: &Arc<dyn MemoryDB>,
        generation: i64,
        id: HyUuid,
        ids: &[HyUuid],
    ) -> Result<()> {
        Self::set_many_checked(memorydb, Namespace::Vk, generation, &[vk_key(&id)], ids).await
    }

    pub async fn delete_vk(memorydb: &Arc<dyn MemoryDB>, id: HyUuid) -> Result<()> {
        cache::delete(memorydb, &vk_key(&id)).await
    }

    pub async fn delete_vks(memorydb: &Arc<dyn MemoryDB>, ids: &[HyUuid]) -> Result<()> {
        let keys = ids.iter().map(vk_key).collect::<Vec<_>>();
        cache::delete_many(memorydb, &keys).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use actix_cloud::memorydb::{MemoryDB, default::DefaultBackend};
    use actix_cloud::tokio;
    use actix_cloud_extra::HyUuid;

    use super::{Cached, Namespace, RouteCacheRepo};
    use crate::core::entity::{router_policies, upstream_llms, upstream_mcps};

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    #[actix_cloud::tokio::test]
    async fn generations_start_at_zero_and_are_independent() {
        let memorydb = memory();
        assert_eq!(
            RouteCacheRepo::generation(&memorydb, Namespace::Vk)
                .await
                .unwrap(),
            0
        );
        RouteCacheRepo::bump_generation(&memorydb, Namespace::Vk)
            .await
            .unwrap();
        RouteCacheRepo::bump_generation(&memorydb, Namespace::Vk)
            .await
            .unwrap();
        assert_eq!(
            RouteCacheRepo::generation(&memorydb, Namespace::Vk)
                .await
                .unwrap(),
            2
        );
        for namespace in [
            Namespace::Policy,
            Namespace::Llm,
            Namespace::Mcp,
            Namespace::McpTools,
        ] {
            assert_eq!(
                RouteCacheRepo::generation(&memorydb, namespace)
                    .await
                    .unwrap(),
                0
            );
        }
    }

    #[actix_cloud::tokio::test]
    async fn stale_vk_fill_is_dropped_after_an_invalidation() {
        let memorydb = memory();
        let vkid = HyUuid::new();
        // The filler reads the generation before its database read.
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Vk)
            .await
            .unwrap();
        // A concurrent invalidation bumps the generation.
        RouteCacheRepo::bump_generation(&memorydb, Namespace::Vk)
            .await
            .unwrap();
        // The stale fill is dropped by the post-set generation check.
        RouteCacheRepo::set_vk_checked(&memorydb, generation, vkid, &[HyUuid::new()])
            .await
            .unwrap();
        assert!(
            RouteCacheRepo::get_vk(&memorydb, vkid)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_cloud::tokio::test]
    async fn fresh_vk_fill_is_cached() {
        let memorydb = memory();
        let vkid = HyUuid::new();
        let ids = [HyUuid::new()];
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Vk)
            .await
            .unwrap();
        RouteCacheRepo::set_vk_checked(&memorydb, generation, vkid, &ids)
            .await
            .unwrap();
        assert_eq!(
            RouteCacheRepo::get_vk(&memorydb, vkid).await.unwrap(),
            Some(ids.to_vec())
        );
    }

    #[actix_cloud::tokio::test]
    async fn policies_round_trip_as_values() {
        let memorydb = memory();
        let policy = router_policies::Model {
            id: HyUuid::new(),
            priority: 1,
            condition: "true".to_owned(),
            policy: r#""a.b""#.to_owned(),
            enable: true,
            ..Default::default()
        };
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Policy)
            .await
            .unwrap();
        RouteCacheRepo::set_policies_checked(&memorydb, generation, std::slice::from_ref(&policy))
            .await
            .unwrap();
        match RouteCacheRepo::get_policy(&memorydb, policy.id)
            .await
            .unwrap()
        {
            Some(Cached::Value(cached)) => assert_eq!(cached, policy),
            _ => panic!("policy was not cached as a value"),
        }
    }

    #[actix_cloud::tokio::test]
    async fn absent_policies_are_cached_negatively() {
        let memorydb = memory();
        let id = HyUuid::new();
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Policy)
            .await
            .unwrap();
        RouteCacheRepo::set_policies_absent(&memorydb, generation, &[id])
            .await
            .unwrap();
        match RouteCacheRepo::get_policy(&memorydb, id).await.unwrap() {
            Some(Cached::Absent) => {}
            _ => panic!("missing policy was not cached negatively"),
        }
    }

    #[actix_cloud::tokio::test]
    async fn upstream_name_entries_round_trip() {
        let memorydb = memory();
        let upstream = upstream_llms::Model {
            id: HyUuid::new(),
            name: "upstream".to_owned(),
            ..Default::default()
        };
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Llm)
            .await
            .unwrap();
        RouteCacheRepo::set_llm_checked(&memorydb, generation, &upstream)
            .await
            .unwrap();
        match RouteCacheRepo::get_llm_name(&memorydb, &upstream.name)
            .await
            .unwrap()
        {
            Some(Cached::Value(id)) => assert_eq!(id, upstream.id),
            _ => panic!("upstream name was not cached as a value"),
        }
    }

    #[actix_cloud::tokio::test]
    async fn absent_upstream_names_are_cached_negatively() {
        let memorydb = memory();
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Llm)
            .await
            .unwrap();
        RouteCacheRepo::set_llm_name_absent(&memorydb, generation, "missing")
            .await
            .unwrap();
        match RouteCacheRepo::get_llm_name(&memorydb, "missing")
            .await
            .unwrap()
        {
            Some(Cached::Absent) => {}
            _ => panic!("missing upstream name was not cached negatively"),
        }
    }

    #[actix_cloud::tokio::test]
    async fn stale_upstream_fill_drops_id_and_name() {
        let memorydb = memory();
        let upstream = upstream_llms::Model {
            id: HyUuid::new(),
            name: "upstream".to_owned(),
            ..Default::default()
        };
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Llm)
            .await
            .unwrap();
        RouteCacheRepo::bump_generation(&memorydb, Namespace::Llm)
            .await
            .unwrap();
        RouteCacheRepo::set_llm_checked(&memorydb, generation, &upstream)
            .await
            .unwrap();
        assert!(
            RouteCacheRepo::get_llm(&memorydb, upstream.id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            RouteCacheRepo::get_llm_name(&memorydb, &upstream.name)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_cloud::tokio::test]
    async fn mcp_entries_round_trip_and_clear() {
        let memorydb = memory();
        let mcp = upstream_mcps::Model {
            id: HyUuid::new(),
            name: "files".to_owned(),
            ..Default::default()
        };
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Mcp)
            .await
            .unwrap();
        RouteCacheRepo::set_mcp_checked(&memorydb, generation, &mcp)
            .await
            .unwrap();
        match RouteCacheRepo::get_mcp(&memorydb, &mcp.name).await.unwrap() {
            Some(Cached::Value(cached)) => assert_eq!(cached, mcp),
            _ => panic!("upstream MCP was not cached as a value"),
        }
        RouteCacheRepo::delete_mcp_names(&memorydb, std::slice::from_ref(&mcp.name))
            .await
            .unwrap();
        assert!(
            RouteCacheRepo::get_mcp(&memorydb, &mcp.name)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_cloud::tokio::test]
    async fn absent_mcp_names_are_cached_negatively() {
        let memorydb = memory();
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Mcp)
            .await
            .unwrap();
        RouteCacheRepo::set_mcp_absent(&memorydb, generation, "missing")
            .await
            .unwrap();
        match RouteCacheRepo::get_mcp(&memorydb, "missing").await.unwrap() {
            Some(Cached::Absent) => {}
            _ => panic!("missing upstream MCP was not cached negatively"),
        }
    }

    #[actix_cloud::tokio::test]
    async fn mcp_tools_round_trip_and_clear() {
        let memorydb = memory();
        let vkid = HyUuid::new();
        let upstream_id = HyUuid::new();
        let tools = BTreeSet::from(["read_file".to_owned(), "write_file".to_owned()]);
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::McpTools)
            .await
            .unwrap();
        RouteCacheRepo::set_mcp_tools_checked(&memorydb, generation, vkid, upstream_id, &tools)
            .await
            .unwrap();
        assert_eq!(
            RouteCacheRepo::get_mcp_tools(&memorydb, vkid, upstream_id)
                .await
                .unwrap(),
            Some(tools)
        );
        RouteCacheRepo::delete_all_mcp_tools(&memorydb)
            .await
            .unwrap();
        assert!(
            RouteCacheRepo::get_mcp_tools(&memorydb, vkid, upstream_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_cloud::tokio::test]
    async fn stale_mcp_fill_is_dropped() {
        let memorydb = memory();
        let mcp = upstream_mcps::Model {
            id: HyUuid::new(),
            name: "files".to_owned(),
            ..Default::default()
        };
        let generation = RouteCacheRepo::generation(&memorydb, Namespace::Mcp)
            .await
            .unwrap();
        RouteCacheRepo::bump_generation(&memorydb, Namespace::Mcp)
            .await
            .unwrap();
        RouteCacheRepo::set_mcp_checked(&memorydb, generation, &mcp)
            .await
            .unwrap();
        assert!(
            RouteCacheRepo::get_mcp(&memorydb, &mcp.name)
                .await
                .unwrap()
                .is_none()
        );
    }
}
