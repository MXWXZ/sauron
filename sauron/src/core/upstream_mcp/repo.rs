use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    DbErr, QuerySelect,
    prelude::*,
    sea_query::{Expr, ExprTrait},
};

use crate::core::{
    LAST_ERROR_UNKNOWN,
    entity::upstream_mcps,
    upstream_mcp::{UpstreamMcpCreateReqData, UpstreamMcpUpdateReqData},
};

pub(super) struct UpstreamMcpRepo;

impl From<UpstreamMcpUpdateReqData> for upstream_mcps::ActiveModel {
    fn from(data: UpstreamMcpUpdateReqData) -> Self {
        Self {
            name: data.name.map_or(NotSet, Set),
            url: data.url.map_or(NotSet, Set),
            headers: data.headers.map_or(NotSet, Set),
            tools: data.tools.map_or(NotSet, Set),
            idle_timeout: data.idle_timeout.map_or(NotSet, Set),
            timeout: data.timeout.map_or(NotSet, Set),
            enable: data.enable.map_or(NotSet, Set),
            ..Default::default()
        }
    }
}

#[default_repo(upstream_mcps)]
impl UpstreamMcpRepo {
    pub async fn create<C>(
        db: &C,
        data: UpstreamMcpCreateReqData,
    ) -> Result<upstream_mcps::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::ActiveModel {
            name: Set(data.name),
            url: Set(data.url),
            headers: Set(data.headers),
            tools: Set(data.tools),
            idle_timeout: Set(data.idle_timeout),
            timeout: Set(data.timeout),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    pub async fn update<C>(
        db: &C,
        id: HyUuid,
        data: UpstreamMcpUpdateReqData,
    ) -> Result<upstream_mcps::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        let mut mcp = upstream_mcps::ActiveModel::from(data);
        mcp.id = Set(id);
        mcp.last_error = Set(Some(LAST_ERROR_UNKNOWN.to_owned()));
        mcp.update(db).await
    }

    pub async fn update_last_error<C>(
        db: &C,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<upstream_mcps::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::ActiveModel {
            id: Set(id),
            last_error: Set(last_error),
            ..Default::default()
        }
        .update(db)
        .await
    }

    /// Record `error` only when no concrete error is stored yet.
    pub async fn set_first_error<C>(
        db: &C,
        id: HyUuid,
        error: String,
    ) -> Result<Option<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        let unset = upstream_mcps::Column::LastError
            .is_null()
            .or(upstream_mcps::Column::LastError.eq(LAST_ERROR_UNKNOWN));
        Ok(upstream_mcps::Entity::update_many()
            .col_expr(upstream_mcps::Column::LastError, Expr::val(error))
            .col_expr(upstream_mcps::Column::UpdatedAt, Expr::current_timestamp())
            .filter(upstream_mcps::COLUMN.id.eq(id))
            .filter(unset)
            .exec_with_returning(db)
            .await?
            .into_iter()
            .next())
    }

    /// Clear `last_error` only when a value is stored.
    pub async fn clear_error<C>(db: &C, id: HyUuid) -> Result<Option<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        Ok(upstream_mcps::Entity::update_many()
            .col_expr(
                upstream_mcps::Column::LastError,
                Expr::val(Option::<String>::None),
            )
            .col_expr(upstream_mcps::Column::UpdatedAt, Expr::current_timestamp())
            .filter(upstream_mcps::COLUMN.id.eq(id))
            .filter(upstream_mcps::Column::LastError.is_not_null())
            .exec_with_returning(db)
            .await?
            .into_iter()
            .next())
    }

    pub async fn find_by_name<C>(db: &C, name: &str) -> Result<Option<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::Entity::find()
            .filter(upstream_mcps::COLUMN.name.eq(name))
            .one(db)
            .await
    }

    pub async fn find_many<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::Entity::find()
            .filter(upstream_mcps::COLUMN.id.is_in(ids.iter().copied()))
            .all(db)
            .await
    }

    pub async fn find_names<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<(HyUuid, String)>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::Entity::find()
            .select_only()
            .column(upstream_mcps::Column::Id)
            .column(upstream_mcps::Column::Name)
            .filter(upstream_mcps::COLUMN.id.is_in(ids.iter().copied()))
            .into_tuple::<(HyUuid, String)>()
            .all(db)
            .await
    }

    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    pub async fn delete_many<C>(db: &C, ids: &[HyUuid]) -> Result<u64, DbErr>
    where
        C: ConnectionTrait,
    {
        let result = upstream_mcps::Entity::delete_many()
            .filter(upstream_mcps::COLUMN.id.is_in(ids.iter().copied()))
            .exec(db)
            .await?;
        Ok(result.rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use actix_cloud::tokio;
    use sea_orm::{DbBackend, MockDatabase, Value};

    use super::*;

    #[actix_cloud::tokio::test]
    async fn find_names_decodes_pairs() {
        let id = HyUuid::new();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([
                ("id".to_owned(), Value::Uuid(Some(id.0))),
                ("name".to_owned(), Value::String(Some("files".to_owned()))),
            ])]])
            .into_connection();
        let names = UpstreamMcpRepo::find_names(&db, &[id]).await.unwrap();
        assert_eq!(names, vec![(id, "files".to_owned())]);
    }

    fn model(id: HyUuid) -> upstream_mcps::Model {
        upstream_mcps::Model {
            id,
            name: "files".to_owned(),
            ..Default::default()
        }
    }

    #[actix_cloud::tokio::test]
    async fn set_first_error_is_conditional() {
        let id = HyUuid::new();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(id)]])
            .into_connection();
        let updated = UpstreamMcpRepo::set_first_error(&db, id, "boom".to_owned())
            .await
            .unwrap();
        assert!(updated.is_some());

        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"UPDATE "upstream_mcps""#), "{sql}");
        assert!(sql.contains(r#""last_error" IS NULL"#), "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
        assert!(sql.contains("RETURNING"), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn clear_error_is_conditional() {
        let id = HyUuid::new();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(id)]])
            .into_connection();
        let updated = UpstreamMcpRepo::clear_error(&db, id).await.unwrap();
        assert!(updated.is_some());

        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.starts_with(r#"UPDATE "upstream_mcps""#), "{sql}");
        assert!(sql.contains(r#""last_error" IS NOT NULL"#), "{sql}");
        assert!(sql.contains("RETURNING"), "{sql}");
    }
}
