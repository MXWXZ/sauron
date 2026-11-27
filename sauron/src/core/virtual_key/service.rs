use std::collections::{BTreeSet, HashMap};

use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*, sea_query::ExprTrait};

use crate::core::{
    entity::{billing::VirtualKeyQuota, router_policies, virtual_keys},
    ilike_id, ilike_query, ilike_term,
    router_policy::{
        RouterPolicyListQuery,
        service::{RouterPolicyService, list_condition},
    },
    upstream_mcp::service::{UpstreamMcpService, UpstreamMcpServiceError},
    virtual_key::{
        VIRTUAL_KEY_PREFIX, VirtualKeyListQuery, VirtualKeyMcpToolGrantsReqData,
        VirtualKeyMcpToolGroupRespData, VirtualKeyMcpToolListRespData, VirtualKeyUpdateReqData,
        repo::{VirtualKeyMcpToolRepo, VirtualKeyRepo, VirtualKeyRouterPolicyRepo},
    },
};

#[derive(Debug, thiserror::Error)]
pub enum VirtualKeyServiceError {
    #[error("virtual key not found")]
    NotFound,
    #[error("router policy not found")]
    RouterPolicyNotFound,
    #[error("router policy authorization not found")]
    AuthorizationNotFound,
    #[error("upstream MCP not found")]
    UpstreamMcpNotFound,
    #[error("MCP tool not found: {0}")]
    McpToolNotFound(String),
    #[error("virtual key name already exists")]
    NameExists,
    #[error("virtual key already exists")]
    KeyExists,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<UpstreamMcpServiceError> for VirtualKeyServiceError {
    fn from(err: UpstreamMcpServiceError) -> Self {
        Self::Other(err.into())
    }
}

pub struct VirtualKeyService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> VirtualKeyService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    pub async fn find_by_key(
        &self,
        key: &str,
    ) -> Result<Option<virtual_keys::Model>, VirtualKeyServiceError> {
        Ok(VirtualKeyRepo::find_by_key(self.db, key).await?)
    }

    /// List virtual keys, newest first by default; `q` matches names and ids
    /// case-insensitively, `enable` filters the enable state, and `sort`
    /// accepts `priority`/`created_at` with an optional `-` prefix.
    pub async fn list(
        &self,
        filter: VirtualKeyListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<virtual_keys::Model>, u64), VirtualKeyServiceError> {
        let VirtualKeyListQuery { q, enable, sort } = filter;
        let cond = Condition::new_all()
            .add_option(q.as_ref().and_then(|q| {
                ilike_query(q, |term| {
                    ilike_term(&virtual_keys::Column::Name, term)
                        .or(ilike_id(&virtual_keys::Column::Id, term))
                })
            }))
            .add_option(enable.map(|enable| virtual_keys::Column::Enable.is_in(enable)))
            .parse_sort_option(
                &sort,
                vec![
                    virtual_keys::Column::CreatedAt.into(),
                    virtual_keys::Column::Priority.into(),
                ],
            );
        // Keep the default order when no valid sort was requested.
        let cond = if cond.order.is_empty() {
            cond.add_sort(virtual_keys::Column::CreatedAt.into_expr(), Order::Desc)
        } else {
            cond
        };
        let cond = cond.add_page(page);
        Ok(VirtualKeyRepo::find(self.db, cond)
            .await
            .map_err(anyhow::Error::from)?)
    }

    /// List router policies authorized to virtual key `id`.
    pub async fn list_router_policies(
        &self,
        id: HyUuid,
        filter: RouterPolicyListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<router_policies::Model>, u64), VirtualKeyServiceError> {
        self.get(id).await?;
        let cond = list_condition(filter).add_page(page);
        Ok(VirtualKeyRouterPolicyRepo::find_authorized_policies(self.db, id, cond).await?)
    }

    pub async fn get(&self, id: HyUuid) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        VirtualKeyRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(VirtualKeyServiceError::NotFound)
    }

    pub async fn router_policy_ids(
        &self,
        id: HyUuid,
    ) -> Result<Vec<HyUuid>, VirtualKeyServiceError> {
        Ok(VirtualKeyRouterPolicyRepo::find_policy_ids(self.db, id).await?)
    }

    pub async fn virtual_key_ids_for_policies(
        &self,
        policy_ids: &[HyUuid],
    ) -> Result<Vec<HyUuid>, VirtualKeyServiceError> {
        Ok(VirtualKeyRouterPolicyRepo::find_virtual_key_ids(self.db, policy_ids).await?)
    }

    /// Authorize `policy_ids` to virtual key `id`, returning the policies in
    /// request order; already-authorized ids are ignored.
    pub async fn authorize_router_policies(
        &self,
        id: HyUuid,
        policy_ids: Vec<HyUuid>,
    ) -> Result<Vec<router_policies::Model>, VirtualKeyServiceError> {
        self.get(id).await?;
        let mut policies: HashMap<HyUuid, router_policies::Model> =
            RouterPolicyService::new(self.db)
                .find_many(&policy_ids)
                .await
                .map_err(|e| VirtualKeyServiceError::Other(e.into()))?
                .into_iter()
                .map(|policy| (policy.id, policy))
                .collect();
        if policy_ids
            .iter()
            .any(|policy_id| !policies.contains_key(policy_id))
        {
            return Err(VirtualKeyServiceError::RouterPolicyNotFound);
        }
        VirtualKeyRouterPolicyRepo::create_many(self.db, id, &policy_ids).await?;
        Ok(policy_ids
            .into_iter()
            .filter_map(|policy_id| policies.remove(&policy_id))
            .collect())
    }

    /// Tool names authorized to virtual key `id` for upstream MCP `upstream_id`.
    pub async fn mcp_tool_names(
        &self,
        id: HyUuid,
        upstream_id: HyUuid,
    ) -> Result<BTreeSet<String>, VirtualKeyServiceError> {
        Ok(
            VirtualKeyMcpToolRepo::find_tool_names(self.db, id, upstream_id)
                .await?
                .into_iter()
                .collect(),
        )
    }

    /// List MCP tools authorized to virtual key `id`, grouped by upstream MCP.
    pub async fn list_mcp_tools(
        &self,
        id: HyUuid,
    ) -> Result<VirtualKeyMcpToolListRespData, VirtualKeyServiceError> {
        self.get(id).await?;
        self.mcp_tool_groups(id).await
    }

    async fn mcp_tool_groups(
        &self,
        id: HyUuid,
    ) -> Result<VirtualKeyMcpToolListRespData, VirtualKeyServiceError> {
        let grants = VirtualKeyMcpToolRepo::find_grants(self.db, id).await?;
        if grants.is_empty() {
            return Ok(VirtualKeyMcpToolListRespData { items: Vec::new() });
        }
        let upstream_ids: Vec<_> = grants.iter().map(|(upstream_id, _)| *upstream_id).collect();
        let mut names: HashMap<_, _> = UpstreamMcpService::new(self.db)
            .find_names(&upstream_ids)
            .await?
            .into_iter()
            .collect();

        let mut items: Vec<VirtualKeyMcpToolGroupRespData> = Vec::new();
        for (upstream_id, tool_name) in grants {
            match items.last_mut() {
                Some(group) if group.upstream_mcp_id == upstream_id => {
                    group.tools.push(tool_name);
                }
                _ => {
                    let upstream_mcp_name = names
                        .remove(&upstream_id)
                        .ok_or(VirtualKeyServiceError::UpstreamMcpNotFound)?;
                    items.push(VirtualKeyMcpToolGroupRespData {
                        upstream_mcp_id: upstream_id,
                        upstream_mcp_name,
                        tools: vec![tool_name],
                    });
                }
            }
        }
        items.sort_by(|a, b| {
            a.upstream_mcp_name
                .cmp(&b.upstream_mcp_name)
                .then_with(|| a.upstream_mcp_id.0.cmp(&b.upstream_mcp_id.0))
        });
        Ok(VirtualKeyMcpToolListRespData { items })
    }

    /// Authorize tools to virtual key `id`; existing grants are ignored.
    pub async fn authorize_mcp_tools(
        &self,
        id: HyUuid,
        data: VirtualKeyMcpToolGrantsReqData,
    ) -> Result<VirtualKeyMcpToolListRespData, VirtualKeyServiceError> {
        self.get(id).await?;
        let upstream_ids = data.upstream_ids();
        let upstreams: HashMap<_, _> = UpstreamMcpService::new(self.db)
            .find_many(&upstream_ids)
            .await?
            .into_iter()
            .map(|mcp| (mcp.id, mcp))
            .collect();

        let mut grants = Vec::new();
        for item in data.items {
            let upstream = upstreams
                .get(&item.upstream_mcp_id)
                .ok_or(VirtualKeyServiceError::UpstreamMcpNotFound)?;
            for tool in item.tools {
                if !upstream.tools.0.contains_key(&tool) {
                    return Err(VirtualKeyServiceError::McpToolNotFound(tool));
                }
                grants.push((item.upstream_mcp_id, tool));
            }
        }
        if !grants.is_empty() {
            VirtualKeyMcpToolRepo::create_many(self.db, id, grants).await?;
        }
        self.mcp_tool_groups(id).await
    }

    /// Revoke `(upstream MCP, tool)` grants from virtual key `id`.
    pub async fn delete_mcp_tools(
        &self,
        id: HyUuid,
        data: VirtualKeyMcpToolGrantsReqData,
    ) -> Result<u64, VirtualKeyServiceError> {
        self.get(id).await?;
        let grants: Vec<_> = data
            .items
            .into_iter()
            .flat_map(|item| {
                let upstream_id = item.upstream_mcp_id;
                item.tools.into_iter().map(move |tool| (upstream_id, tool))
            })
            .collect();
        if grants.is_empty() {
            return Ok(0);
        }
        Ok(VirtualKeyMcpToolRepo::delete_many(self.db, id, &grants).await?)
    }

    pub async fn update(
        &self,
        id: HyUuid,
        data: VirtualKeyUpdateReqData,
    ) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        if data.is_noop() {
            return self.get(id).await;
        }
        match VirtualKeyRepo::update(
            self.db,
            id,
            data.name.as_deref(),
            data.priority,
            data.enable,
            data.quota,
        )
        .await
        {
            Ok(vkey) => Ok(vkey),
            // The only unique column PATCH can change is `name`.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(VirtualKeyServiceError::NameExists)
            }
            Err(DbErr::RecordNotUpdated) => Err(VirtualKeyServiceError::NotFound),
            Err(e) => Err(VirtualKeyServiceError::Other(e.into())),
        }
    }
    pub async fn delete_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<virtual_keys::Model>, VirtualKeyServiceError> {
        Ok(VirtualKeyRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }

    pub async fn delete(&self, id: HyUuid) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        let model = VirtualKeyRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(VirtualKeyServiceError::NotFound)
    }

    pub async fn delete_router_policies(
        &self,
        id: HyUuid,
        policy_ids: &[HyUuid],
    ) -> Result<u64, VirtualKeyServiceError> {
        self.get(id).await?;
        Ok(VirtualKeyRouterPolicyRepo::delete_many_pairs(self.db, id, policy_ids).await?)
    }

    pub async fn delete_router_policy(
        &self,
        id: HyUuid,
        policy_id: HyUuid,
    ) -> Result<(), VirtualKeyServiceError> {
        self.get(id).await?;
        let deleted =
            VirtualKeyRouterPolicyRepo::delete_many_pairs(self.db, id, &[policy_id]).await?;
        if deleted == 0 {
            Err(VirtualKeyServiceError::AuthorizationNotFound)
        } else {
            Ok(())
        }
    }

    /// Create an enabled virtual key, generating a `sk-dl-<uuid>` key when
    /// `key` is omitted.
    pub async fn create(
        &self,
        name: &str,
        priority: i32,
        key: Option<&str>,
        quota: VirtualKeyQuota,
    ) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        let key = key
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{VIRTUAL_KEY_PREFIX}{}", HyUuid::new()));
        match VirtualKeyRepo::create(self.db, name, &key, priority, quota).await {
            Ok(vkey) => Ok(vkey),
            // The database enforces both unique columns; tell the caller
            // which one is already taken.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                if VirtualKeyRepo::find_by_name(self.db, name).await?.is_some() {
                    Err(VirtualKeyServiceError::NameExists)
                } else {
                    Err(VirtualKeyServiceError::KeyExists)
                }
            }
            Err(e) => Err(VirtualKeyServiceError::Other(e.into())),
        }
    }
}
