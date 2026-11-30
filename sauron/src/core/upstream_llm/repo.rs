use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    DbErr, QuerySelect,
    prelude::*,
};

use crate::core::{
    LAST_ERROR_UNKNOWN,
    entity::upstream_llms,
    upstream_llm::{UpstreamLlmCreateReqData, UpstreamLlmUpdateReqData},
};

pub(super) struct UpstreamLlmRepo;

impl From<UpstreamLlmUpdateReqData> for upstream_llms::ActiveModel {
    fn from(data: UpstreamLlmUpdateReqData) -> Self {
        Self {
            name: data.name.map_or(NotSet, Set),
            endpoints: data.config.endpoints.map_or(NotSet, Set),
            model_endpoints: data.config.model_endpoints.map_or(NotSet, Set),
            model_schema: data.config.model_schema.map_or(NotSet, Set),
            openai_base: data.config.openai_base.map_or(NotSet, Set),
            anthropic_base: data.config.anthropic_base.map_or(NotSet, Set),
            api_key: data.api_key.map_or(NotSet, Set),
            idle_timeout: data.config.idle_timeout.map_or(NotSet, Set),
            timeout: data.config.timeout.map_or(NotSet, Set),
            max_concurrency: data.config.max_concurrency.map_or(NotSet, Set),
            pricing: data.config.pricing.map_or(NotSet, Set),
            quota: data.config.quota.map_or(NotSet, Set),
            max_retry: data.config.max_retry.map_or(NotSet, Set),
            max_cooldown: data.config.max_cooldown.map_or(NotSet, Set),
            enable: data.config.enable.map_or(NotSet, Set),
            ..Default::default()
        }
    }
}

#[default_repo(upstream_llms)]
impl UpstreamLlmRepo {
    pub async fn find_by_name<C>(db: &C, name: &str) -> Result<Option<upstream_llms::Model>>
    where
        C: ConnectionTrait,
    {
        upstream_llms::Entity::find()
            .filter(upstream_llms::COLUMN.name.eq(name))
            .one(db)
            .await
            .map_err(Into::into)
    }

    /// Names among `names` that already exist.
    pub async fn find_existing_names<C>(db: &C, names: &[String]) -> Result<Vec<String>>
    where
        C: ConnectionTrait,
    {
        Ok(upstream_llms::Entity::find()
            .select_only()
            .column(upstream_llms::Column::Name)
            .filter(upstream_llms::Column::Name.is_in(names.iter().cloned()))
            .into_tuple::<String>()
            .all(db)
            .await?)
    }

    /// Ids and names of `ids` that exist.
    pub async fn find_names<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<(HyUuid, String)>>
    where
        C: ConnectionTrait,
    {
        Ok(upstream_llms::Entity::find()
            .select_only()
            .column(upstream_llms::Column::Id)
            .column(upstream_llms::Column::Name)
            .filter(upstream_llms::Column::Id.is_in(ids.iter().copied()))
            .into_tuple::<(HyUuid, String)>()
            .all(db)
            .await?)
    }

    pub async fn create<C>(
        db: &C,
        data: UpstreamLlmCreateReqData,
    ) -> Result<upstream_llms::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::ActiveModel {
            name: Set(data.name),
            endpoints: Set(data.config.endpoints),
            model_endpoints: Set(data.config.model_endpoints),
            model_schema: Set(data.config.model_schema),
            openai_base: Set(data.config.openai_base),
            anthropic_base: Set(data.config.anthropic_base),
            api_key: Set(data.api_key),
            idle_timeout: Set(data.config.idle_timeout),
            timeout: Set(data.config.timeout),
            max_concurrency: Set(data.config.max_concurrency.unwrap_or(0)),
            pricing: Set(data.config.pricing.unwrap_or_default()),
            quota: Set(data.config.quota.unwrap_or_default()),
            max_retry: Set(data.config.max_retry),
            max_cooldown: Set(data.config.max_cooldown),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    pub async fn update<C>(
        db: &C,
        id: HyUuid,
        data: UpstreamLlmUpdateReqData,
    ) -> Result<upstream_llms::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        let mut upstream = upstream_llms::ActiveModel::from(data);
        upstream.id = Set(id);
        upstream.last_error = Set(Some(LAST_ERROR_UNKNOWN.to_owned()));
        upstream.update(db).await
    }

    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<upstream_llms::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    pub async fn delete_many<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<upstream_llms::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::Entity::delete_many()
            .filter(upstream_llms::COLUMN.id.is_in(ids.iter().copied()))
            .exec_with_returning(db)
            .await
    }

    pub async fn update_last_error<C>(
        db: &C,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<upstream_llms::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::ActiveModel {
            id: Set(id),
            last_error: Set(last_error),
            ..Default::default()
        }
        .update(db)
        .await
    }
}
