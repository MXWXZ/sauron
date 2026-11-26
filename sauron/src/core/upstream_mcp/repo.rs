use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    DbErr,
    prelude::*,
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

    pub async fn find_by_name<C>(db: &C, name: &str) -> Result<Option<upstream_mcps::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_mcps::Entity::find()
            .filter(upstream_mcps::COLUMN.name.eq(name))
            .one(db)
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
