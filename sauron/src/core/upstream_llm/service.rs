use actix_cloud::{
    anyhow::{self, Result},
    utils::is_default,
};
use actix_cloud_extra::{
    HyUuid,
    api::{Condition, IntoExpr as _, PaginationParam},
};
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*};

use crate::core::{
    entity::upstream_llms,
    upstream_llm::{
        UpstreamLlmCreateReqData, UpstreamLlmListQuery, UpstreamLlmUpdateReqData,
        repo::UpstreamLlmRepo,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum UpstreamLlmServiceError {
    #[error("upstream LLM not found")]
    NotFound,
    #[error("upstream LLM name already exists")]
    NameExists,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct UpstreamLlmService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> UpstreamLlmService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// List upstream LLMs, newest first by default, one page at a time.
    ///
    /// When `q` is set, only upstreams whose name contains it are kept. When
    /// `provider` is set, only upstreams with a matching provider are kept.
    /// When `enable` is set, only upstreams whose enable state is in the list
    /// are kept. `sort` accepts `created_at`/`+created_at` (ascending) or
    /// `-created_at` (descending); unknown values are ignored.
    pub async fn list(
        &self,
        filter: UpstreamLlmListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<upstream_llms::Model>, u64), UpstreamLlmServiceError> {
        let UpstreamLlmListQuery {
            q,
            provider,
            enable,
            sort,
        } = filter;
        let cond = Condition::new_all()
            .add_option(
                q.as_ref()
                    .filter(|q| !q.is_empty())
                    .map(|q| q.like_expr(upstream_llms::Column::Name)),
            )
            .add_option(provider.map(|provider| upstream_llms::Column::Provider.is_in(provider)))
            .add_option(enable.map(|enable| upstream_llms::Column::Enable.is_in(enable)))
            .parse_sort_option(&sort, vec![upstream_llms::Column::CreatedAt.into()]);
        // Keep the default order when no valid sort was requested.
        let cond = if cond.order.is_empty() {
            cond.add_sort(upstream_llms::Column::CreatedAt.into_expr(), Order::Desc)
        } else {
            cond
        };
        let cond = cond.add_page(page);
        Ok(UpstreamLlmRepo::find(self.db, cond).await?)
    }

    /// Get upstream LLM `id`, return the model.
    pub async fn get(&self, id: HyUuid) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        UpstreamLlmRepo::find_by_id(self.db, &id)
            .await?
            .ok_or(UpstreamLlmServiceError::NotFound)
    }

    /// Create an upstream LLM from `data`; the new upstream is enabled.
    pub async fn create(
        &self,
        data: UpstreamLlmCreateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        match UpstreamLlmRepo::create(self.db, data).await {
            Ok(upstream) => Ok(upstream),
            // `name` is the only unique column.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamLlmServiceError::NameExists)
            }
            Err(e) => Err(UpstreamLlmServiceError::Other(e.into())),
        }
    }

    /// Update the provided fields of upstream LLM `id`, return the updated
    /// model. An empty payload returns the current model unchanged.
    pub async fn update(
        &self,
        id: HyUuid,
        data: UpstreamLlmUpdateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        if is_default(&data) {
            return self.get(id).await;
        }
        match UpstreamLlmRepo::update(self.db, id, data).await {
            Ok(upstream) => Ok(upstream),
            // The only unique column PATCH can change is `name`.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamLlmServiceError::NameExists)
            }
            Err(DbErr::RecordNotUpdated) => Err(UpstreamLlmServiceError::NotFound),
            Err(e) => Err(UpstreamLlmServiceError::Other(e.into())),
        }
    }

    /// Delete upstream LLM `id`, return the deleted model.
    pub async fn delete(
        &self,
        id: HyUuid,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        let model = UpstreamLlmRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(UpstreamLlmServiceError::NotFound)
    }

    /// Delete every upstream LLM in `ids`, return the number of deleted rows.
    /// Missing ids are ignored.
    pub async fn delete_many(&self, ids: &[HyUuid]) -> Result<u64, UpstreamLlmServiceError> {
        Ok(UpstreamLlmRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }
}
