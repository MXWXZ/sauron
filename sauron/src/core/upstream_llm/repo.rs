use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    DbErr,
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
            endpoints: data.endpoints.map_or(NotSet, Set),
            model_schema: data.model_schema.map_or(NotSet, Set),
            openai_base: data.openai_base.map_or(NotSet, Set),
            anthropic_base: data.anthropic_base.map_or(NotSet, Set),
            api_key: data.api_key.map_or(NotSet, Set),
            idle_timeout: data.idle_timeout.map_or(NotSet, Set),
            timeout: data.timeout.map_or(NotSet, Set),
            max_concurrency: data.max_concurrency.map_or(NotSet, Set),
            pricing: data.pricing.map_or(NotSet, Set),
            quota: data.quota.map_or(NotSet, Set),
            max_retry: data.max_retry.map_or(NotSet, Set),
            max_cooldown: data.max_cooldown.map_or(NotSet, Set),
            enable: data.enable.map_or(NotSet, Set),
            ..Default::default()
        }
    }
}

#[default_repo(upstream_llms)]
impl UpstreamLlmRepo {
    /// Find upstream LLM `name`, return the model.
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

    /// Create a new enabled upstream LLM.
    /// If the name already exists, the database returns an error.
    pub async fn create<C>(
        db: &C,
        data: UpstreamLlmCreateReqData,
    ) -> Result<upstream_llms::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::ActiveModel {
            name: Set(data.name),
            endpoints: Set(data.endpoints),
            model_schema: Set(data.model_schema),
            openai_base: Set(data.openai_base),
            anthropic_base: Set(data.anthropic_base),
            api_key: Set(data.api_key),
            idle_timeout: Set(data.idle_timeout),
            timeout: Set(data.timeout),
            max_concurrency: Set(data.max_concurrency.unwrap_or(0)),
            pricing: Set(data.pricing.unwrap_or_default()),
            quota: Set(data.quota.unwrap_or_default()),
            max_retry: Set(data.max_retry),
            max_cooldown: Set(data.max_cooldown),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    /// Update upstream LLM `id`, return the updated model.
    /// If the new name already exists, the database returns an error. A
    /// changed configuration has an unknown state until it is used by a
    /// request, so `last_error` is reset in the same statement.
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

    /// Delete upstream LLM `id`, return the deleted model, or `None` when it
    /// does not exist.
    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<upstream_llms::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    /// Delete every upstream LLM in `ids`, return the deleted models.
    /// Missing ids are ignored.
    pub async fn delete_many<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<upstream_llms::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        upstream_llms::Entity::delete_many()
            .filter(upstream_llms::COLUMN.id.is_in(ids.iter().copied()))
            .exec_with_returning(db)
            .await
    }

    /// Set the `last_error` of upstream LLM `id`, return the updated model.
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
