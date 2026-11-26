use actix_cloud::utils::is_default;
use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*, sea_query::ExprTrait};

use crate::core::{
    cel::CelEngine,
    entity::router_policies,
    ilike_id, ilike_query, ilike_term, json_key_term_expr,
    router_policy::{
        RouterPolicyCreateReqData, RouterPolicyListQuery, RouterPolicyUpdateReqData,
        repo::RouterPolicyRepo,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum RouterPolicyServiceError {
    #[error("router policy not found")]
    NotFound,
    #[error("router policy name already exists")]
    NameExists,
    #[error("router policy priority already exists")]
    PriorityExists,
    #[error("invalid CEL expression: {0}")]
    InvalidCel(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct RouterPolicyService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> RouterPolicyService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// List router policies, lowest priority first by default; `q` matches
    /// names and model ids, `enable` filters the enable state, and `sort`
    /// accepts `priority`/`created_at`.
    pub async fn list(
        &self,
        filter: RouterPolicyListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<router_policies::Model>, u64), RouterPolicyServiceError> {
        let cond = list_condition(filter).add_page(page);
        Ok(RouterPolicyRepo::find(self.db, cond)
            .await
            .map_err(anyhow::Error::from)?)
    }

    /// Create an enabled router policy; `condition` and `policy` must be
    /// syntactically valid CEL expressions.
    pub async fn create(
        &self,
        data: RouterPolicyCreateReqData,
        cel: &CelEngine,
    ) -> Result<router_policies::Model, RouterPolicyServiceError> {
        check_cel(cel, &data.condition)?;
        check_cel(cel, &data.policy)?;
        let name = data.name.clone();
        match RouterPolicyRepo::create(self.db, data).await {
            Ok(policy) => Ok(policy),
            // `name` and `priority` are both unique.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                if RouterPolicyRepo::find_by_name(self.db, &name)
                    .await?
                    .is_some()
                {
                    Err(RouterPolicyServiceError::NameExists)
                } else {
                    Err(RouterPolicyServiceError::PriorityExists)
                }
            }
            Err(e) => Err(RouterPolicyServiceError::Other(e.into())),
        }
    }

    pub async fn get(
        &self,
        id: HyUuid,
    ) -> Result<router_policies::Model, RouterPolicyServiceError> {
        RouterPolicyRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(RouterPolicyServiceError::NotFound)
    }

    pub async fn find_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<router_policies::Model>, RouterPolicyServiceError> {
        Ok(RouterPolicyRepo::find_by_ids(self.db, ids).await?)
    }

    /// Update the provided fields of router policy `id`; provided CEL
    /// expressions must parse.
    pub async fn update(
        &self,
        id: HyUuid,
        data: RouterPolicyUpdateReqData,
        cel: &CelEngine,
    ) -> Result<router_policies::Model, RouterPolicyServiceError> {
        if is_default(&data) {
            return self.get(id).await;
        }
        if let Some(condition) = &data.condition {
            check_cel(cel, condition)?;
        }
        if let Some(policy) = &data.policy {
            check_cel(cel, policy)?;
        }
        let name = data.name.clone();
        match RouterPolicyRepo::update(self.db, id, data).await {
            Ok(policy) => Ok(policy),
            // The only unique columns PATCH can change are `name` and
            // `priority`; the row itself may hold the requested name.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                if let Some(name) = &name
                    && RouterPolicyRepo::find_by_name(self.db, name)
                        .await?
                        .is_some_and(|existing| existing.id != id)
                {
                    Err(RouterPolicyServiceError::NameExists)
                } else {
                    Err(RouterPolicyServiceError::PriorityExists)
                }
            }
            Err(DbErr::RecordNotUpdated) => Err(RouterPolicyServiceError::NotFound),
            Err(e) => Err(RouterPolicyServiceError::Other(e.into())),
        }
    }

    /// Store `last_error` without touching the route cache.
    pub async fn set_last_error(
        &self,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<router_policies::Model, RouterPolicyServiceError> {
        RouterPolicyRepo::update_last_error(self.db, id, last_error)
            .await
            .map_err(|e| match e {
                DbErr::RecordNotUpdated => RouterPolicyServiceError::NotFound,
                e => RouterPolicyServiceError::Other(e.into()),
            })
    }

    pub async fn delete(
        &self,
        id: HyUuid,
    ) -> Result<router_policies::Model, RouterPolicyServiceError> {
        let model = RouterPolicyRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(RouterPolicyServiceError::NotFound)
    }

    pub async fn delete_many(&self, ids: &[HyUuid]) -> Result<u64, RouterPolicyServiceError> {
        Ok(RouterPolicyRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }
}

/// Build the filter and sort condition shared by the policy list endpoints.
/// `q` matches names, ids and model ids.
pub(crate) fn list_condition(filter: RouterPolicyListQuery) -> Condition {
    let RouterPolicyListQuery { q, enable, sort } = filter;
    let cond = Condition::new_all()
        .add_option(q.as_ref().and_then(|q| {
            ilike_query(q, |term| {
                ilike_term(&router_policies::Column::Name, term)
                    .or(json_key_term_expr(
                        &router_policies::Column::ModelSchema,
                        term,
                    ))
                    .or(ilike_id(&router_policies::Column::Id, term))
            })
        }))
        .add_option(enable.map(|enable| router_policies::Column::Enable.is_in(enable)))
        .parse_sort_option(
            &sort,
            vec![
                router_policies::Column::Priority.into(),
                router_policies::Column::CreatedAt.into(),
            ],
        );
    // Keep the default order when no valid sort was requested.
    if cond.order.is_empty() {
        cond.add_sort(router_policies::Column::Priority.into_expr(), Order::Asc)
    } else {
        cond
    }
}

/// Check that `expr` parses as CEL. Variables are resolved at execution time,
/// so references to unbound variables are accepted.
pub fn check_cel(cel: &CelEngine, expr: &str) -> Result<(), RouterPolicyServiceError> {
    cel.check(expr)
        .map_err(|e| RouterPolicyServiceError::InvalidCel(e.to_string()))
}
