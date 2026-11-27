use actix_cloud_extra::{HyUuid, api::Condition, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::Set, Condition as SeaCondition, DbErr, FromQueryResult, QueryOrder, QuerySelect,
    QueryTrait, prelude::*, sea_query::ExprTrait,
};

use crate::core::entity::{
    billing::VirtualKeyQuota, router_policies, upstream_mcps::McpTools, virtual_key_mcp_tools,
    virtual_key_router_policies, virtual_keys,
};

pub(super) struct VirtualKeyRepo;

#[default_repo(virtual_keys)]
impl VirtualKeyRepo {
    pub async fn find_by_name<C>(db: &C, name: &str) -> Result<Option<virtual_keys::Model>>
    where
        C: ConnectionTrait,
    {
        virtual_keys::Entity::find()
            .filter(virtual_keys::COLUMN.name.eq(name))
            .one(db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_by_key<C>(db: &C, key: &str) -> Result<Option<virtual_keys::Model>>
    where
        C: ConnectionTrait,
    {
        virtual_keys::Entity::find()
            .filter(virtual_keys::COLUMN.key.eq(key))
            .one(db)
            .await
            .map_err(Into::into)
    }

    pub async fn create<C>(
        db: &C,
        name: &str,
        key: &str,
        priority: i32,
        quota: VirtualKeyQuota,
    ) -> Result<virtual_keys::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        virtual_keys::ActiveModel {
            name: Set(name.to_owned()),
            key: Set(key.to_owned()),
            priority: Set(priority),
            quota: Set(quota),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    pub async fn update<C>(
        db: &C,
        id: HyUuid,
        name: Option<&str>,
        priority: Option<i32>,
        enable: Option<bool>,
        quota: Option<VirtualKeyQuota>,
    ) -> Result<virtual_keys::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        let mut vkey = virtual_keys::ActiveModel {
            id: Set(id),
            ..Default::default()
        };
        if let Some(name) = name {
            vkey.name = Set(name.to_owned());
        }
        if let Some(priority) = priority {
            vkey.priority = Set(priority);
        }
        if let Some(enable) = enable {
            vkey.enable = Set(enable);
        }
        if let Some(quota) = quota {
            vkey.quota = Set(quota);
        }
        vkey.update(db).await
    }

    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<virtual_keys::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        virtual_keys::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    pub async fn delete_many<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<virtual_keys::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        virtual_keys::Entity::delete_many()
            .filter(virtual_keys::COLUMN.id.is_in(ids.iter().copied()))
            .exec_with_returning(db)
            .await
    }
}

pub(super) struct VirtualKeyRouterPolicyRepo;

impl VirtualKeyRouterPolicyRepo {
    fn authorized_policy_id_query(id: HyUuid) -> Select<virtual_key_router_policies::Entity> {
        virtual_key_router_policies::Entity::find()
            .select_only()
            .column(virtual_key_router_policies::COLUMN.router_policy_id)
            .filter(virtual_key_router_policies::COLUMN.virtual_key_id.eq(id))
    }

    pub async fn find_authorized_policies<C>(
        db: &C,
        id: HyUuid,
        cond: Condition,
    ) -> Result<(Vec<router_policies::Model>, u64)>
    where
        C: ConnectionTrait,
    {
        let subquery = Self::authorized_policy_id_query(id).into_query();
        let query = router_policies::Entity::find()
            .filter(router_policies::COLUMN.id.in_subquery(subquery));
        cond.select_page(query, db)
            .await
            .map_err(anyhow::Error::from)
    }

    pub async fn find_policy_ids<C>(db: &C, id: HyUuid) -> Result<Vec<HyUuid>>
    where
        C: ConnectionTrait,
    {
        Self::authorized_policy_id_query(id)
            .into_tuple::<HyUuid>()
            .all(db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_virtual_key_ids<C>(db: &C, policy_ids: &[HyUuid]) -> Result<Vec<HyUuid>>
    where
        C: ConnectionTrait,
    {
        virtual_key_router_policies::Entity::find()
            .select_only()
            .column(virtual_key_router_policies::COLUMN.virtual_key_id)
            .filter(
                virtual_key_router_policies::COLUMN
                    .router_policy_id
                    .is_in(policy_ids.iter().copied()),
            )
            .distinct()
            .into_tuple::<HyUuid>()
            .all(db)
            .await
            .map_err(Into::into)
    }

    pub async fn create_many<C>(db: &C, id: HyUuid, policy_ids: &[HyUuid]) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let mut rows = Vec::with_capacity(policy_ids.len());
        for policy_id in policy_ids {
            rows.push(
                virtual_key_router_policies::ActiveModel {
                    virtual_key_id: Set(id),
                    router_policy_id: Set(*policy_id),
                    ..Default::default()
                }
                .before_save(db, true)
                .await?,
            );
        }
        virtual_key_router_policies::Entity::insert_many(rows)
            .on_conflict_do_nothing_on([
                virtual_key_router_policies::Column::VirtualKeyId,
                virtual_key_router_policies::Column::RouterPolicyId,
            ])
            .exec(db)
            .await
            .map(|_| ())
            .map_err(Into::into)
    }

    pub async fn delete_many_pairs<C>(db: &C, id: HyUuid, ids: &[HyUuid]) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        virtual_key_router_policies::Entity::delete_many()
            .filter(virtual_key_router_policies::COLUMN.virtual_key_id.eq(id))
            .filter(
                virtual_key_router_policies::COLUMN
                    .router_policy_id
                    .is_in(ids.iter().copied()),
            )
            .exec(db)
            .await
            .map(|result| result.rows_affected)
            .map_err(Into::into)
    }
}

pub(super) struct VirtualKeyMcpToolRepo;

impl VirtualKeyMcpToolRepo {
    pub async fn find_tool_names<C>(
        db: &C,
        vk_id: HyUuid,
        upstream_id: HyUuid,
    ) -> Result<Vec<String>>
    where
        C: ConnectionTrait,
    {
        virtual_key_mcp_tools::Entity::find()
            .select_only()
            .column(virtual_key_mcp_tools::Column::ToolName)
            .filter(virtual_key_mcp_tools::Column::VirtualKeyId.eq(vk_id))
            .filter(virtual_key_mcp_tools::Column::UpstreamMcpId.eq(upstream_id))
            .into_tuple::<String>()
            .all(db)
            .await
            .map_err(Into::into)
    }

    /// Granted `(upstream MCP id, tool name)` pairs, ordered by upstream and
    /// tool.
    pub async fn find_grants<C>(db: &C, vk_id: HyUuid) -> Result<Vec<(HyUuid, String)>>
    where
        C: ConnectionTrait,
    {
        #[derive(Debug, FromQueryResult)]
        struct GrantRow {
            upstream_mcp_id: HyUuid,
            tool_name: String,
        }

        let rows = virtual_key_mcp_tools::Entity::find()
            .select_only()
            .column(virtual_key_mcp_tools::Column::UpstreamMcpId)
            .column(virtual_key_mcp_tools::Column::ToolName)
            .filter(virtual_key_mcp_tools::Column::VirtualKeyId.eq(vk_id))
            .order_by_asc(virtual_key_mcp_tools::Column::UpstreamMcpId)
            .order_by_asc(virtual_key_mcp_tools::Column::ToolName)
            .into_model::<GrantRow>()
            .all(db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.upstream_mcp_id, row.tool_name))
            .collect())
    }

    pub async fn create_many<C>(db: &C, vk_id: HyUuid, grants: Vec<(HyUuid, String)>) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let mut rows = Vec::with_capacity(grants.len());
        for (upstream_id, tool_name) in grants {
            rows.push(
                virtual_key_mcp_tools::ActiveModel {
                    virtual_key_id: Set(vk_id),
                    upstream_mcp_id: Set(upstream_id),
                    tool_name: Set(tool_name),
                    ..Default::default()
                }
                .before_save(db, true)
                .await?,
            );
        }
        virtual_key_mcp_tools::Entity::insert_many(rows)
            .on_conflict_do_nothing_on([
                virtual_key_mcp_tools::Column::VirtualKeyId,
                virtual_key_mcp_tools::Column::UpstreamMcpId,
                virtual_key_mcp_tools::Column::ToolName,
            ])
            .exec(db)
            .await
            .map(|_| ())
            .map_err(Into::into)
    }

    pub async fn delete_many<C>(db: &C, vk_id: HyUuid, grants: &[(HyUuid, String)]) -> Result<u64>
    where
        C: ConnectionTrait,
    {
        let mut pairs = SeaCondition::any();
        for (upstream_id, tool_name) in grants {
            pairs = pairs.add(
                virtual_key_mcp_tools::Column::UpstreamMcpId
                    .eq(*upstream_id)
                    .and(virtual_key_mcp_tools::Column::ToolName.eq(tool_name)),
            );
        }
        virtual_key_mcp_tools::Entity::delete_many()
            .filter(virtual_key_mcp_tools::Column::VirtualKeyId.eq(vk_id))
            .filter(pairs)
            .exec(db)
            .await
            .map(|result| result.rows_affected)
            .map_err(Into::into)
    }

    /// Drop grants for tools that no longer exist on `upstream_id`.
    pub async fn prune_grants<C>(
        db: &C,
        upstream_id: HyUuid,
        tools: &McpTools,
    ) -> Result<u64, DbErr>
    where
        C: ConnectionTrait,
    {
        let mut query = virtual_key_mcp_tools::Entity::delete_many()
            .filter(virtual_key_mcp_tools::Column::UpstreamMcpId.eq(upstream_id));
        if !tools.0.is_empty() {
            query = query
                .filter(virtual_key_mcp_tools::Column::ToolName.is_not_in(tools.0.keys().cloned()));
        }
        query.exec(db).await.map(|result| result.rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use actix_cloud::tokio;
    use sea_orm::{DbBackend, MockDatabase, MockExecResult, Value};

    use super::*;
    use crate::core::entity::upstream_mcps::{McpTool, McpTools};

    #[actix_cloud::tokio::test]
    async fn find_tool_names_decodes_rows() {
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([(
                "tool_name".to_owned(),
                Value::String(Some("read_file".to_owned())),
            )])]])
            .into_connection();
        let names = VirtualKeyMcpToolRepo::find_tool_names(&db, HyUuid::new(), HyUuid::new())
            .await
            .unwrap();
        assert_eq!(names, vec!["read_file".to_owned()]);
    }

    #[actix_cloud::tokio::test]
    async fn find_grants_decodes_pairs() {
        let upstream_id = HyUuid::new();
        let row = BTreeMap::from([
            (
                "upstream_mcp_id".to_owned(),
                Value::Uuid(Some(upstream_id.0)),
            ),
            (
                "tool_name".to_owned(),
                Value::String(Some("read_file".to_owned())),
            ),
        ]);
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row]])
            .into_connection();
        let grants = VirtualKeyMcpToolRepo::find_grants(&db, HyUuid::new())
            .await
            .unwrap();
        assert_eq!(grants, vec![(upstream_id, "read_file".to_owned())]);
    }

    fn exec_db(rows: u64) -> sea_orm::DatabaseConnection {
        MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: rows,
            }])
            .into_connection()
    }

    #[actix_cloud::tokio::test]
    async fn prune_grants_removes_stale_tool_names() {
        let db = exec_db(2);
        let tools = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool::default(),
        )]));
        let count = VirtualKeyMcpToolRepo::prune_grants(&db, HyUuid::new(), &tools)
            .await
            .unwrap();
        assert_eq!(count, 2);

        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(
            sql.starts_with(r#"DELETE FROM "virtual_key_mcp_tools""#),
            "{sql}"
        );
        assert!(sql.contains(r#""upstream_mcp_id" = $"#), "{sql}");
        assert!(sql.contains(r#""tool_name" NOT IN"#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn prune_grants_without_tools_removes_all() {
        let db = exec_db(1);
        VirtualKeyMcpToolRepo::prune_grants(&db, HyUuid::new(), &McpTools::default())
            .await
            .unwrap();

        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(
            sql.starts_with(r#"DELETE FROM "virtual_key_mcp_tools""#),
            "{sql}"
        );
        assert!(!sql.contains("NOT IN"), "{sql}");
    }
}
