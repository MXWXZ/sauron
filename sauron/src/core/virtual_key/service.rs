use std::collections::HashMap;

use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*};

use crate::core::{
    entity::{billing::VirtualKeyQuota, router_policies, virtual_keys},
    ilike_query, ilike_term,
    router_policy::{
        RouterPolicyListQuery,
        service::{RouterPolicyService, list_condition},
    },
    virtual_key::{
        VIRTUAL_KEY_PREFIX, VirtualKeyListQuery, VirtualKeyUpdateReqData,
        repo::{VirtualKeyRepo, VirtualKeyRouterPolicyRepo},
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
    #[error("virtual key name already exists")]
    NameExists,
    #[error("virtual key already exists")]
    KeyExists,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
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

    /// Find virtual key `key`, return the model.
    pub async fn find_by_key(
        &self,
        key: &str,
    ) -> Result<Option<virtual_keys::Model>, VirtualKeyServiceError> {
        Ok(VirtualKeyRepo::find_by_key(self.db, key).await?)
    }

    /// List virtual keys, newest first by default, one page at a time.
    ///
    /// When `q` is set, only keys whose name matches it case-insensitively
    /// are kept. When `enable` is set, only keys whose enable state is in the
    /// list are kept. `sort` accepts `priority` and `created_at`, ascending by
    /// default or descending with a `-` prefix; unknown values are ignored.
    pub async fn list(
        &self,
        filter: VirtualKeyListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<virtual_keys::Model>, u64), VirtualKeyServiceError> {
        let VirtualKeyListQuery { q, enable, sort } = filter;
        let cond =
            Condition::new_all()
                .add_option(q.as_ref().and_then(|q| {
                    ilike_query(q, |term| ilike_term(&virtual_keys::Column::Name, term))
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

    /// List router policies authorized to virtual key `id`, using the same
    /// filters, sort options and pagination as `GET /router-policies`.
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

    /// Get virtual key `id`, return the model.
    pub async fn get(&self, id: HyUuid) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        VirtualKeyRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(VirtualKeyServiceError::NotFound)
    }

    /// Find the router policy ids authorized to virtual key `id`, regardless
    /// of the policies' enable state.
    pub async fn router_policy_ids(
        &self,
        id: HyUuid,
    ) -> Result<Vec<HyUuid>, VirtualKeyServiceError> {
        Ok(VirtualKeyRouterPolicyRepo::find_policy_ids(self.db, id).await?)
    }

    /// Find the ids of virtual keys authorized to any of `policy_ids`.
    pub async fn virtual_key_ids_for_policies(
        &self,
        policy_ids: &[HyUuid],
    ) -> Result<Vec<HyUuid>, VirtualKeyServiceError> {
        Ok(VirtualKeyRouterPolicyRepo::find_virtual_key_ids(self.db, policy_ids).await?)
    }

    /// Authorize `policy_ids` to virtual key `id`, ignoring ids that are
    /// already authorized. Returns the requested policies in request order.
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

    /// Update the name, priority and/or enable state of virtual key `id`,
    /// return the updated model.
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

    /// Delete every virtual key in `ids`, return the deleted models.
    /// Missing ids are ignored.
    pub async fn delete_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<virtual_keys::Model>, VirtualKeyServiceError> {
        Ok(VirtualKeyRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }

    /// Delete virtual key `id`, return the deleted model.
    pub async fn delete(&self, id: HyUuid) -> Result<virtual_keys::Model, VirtualKeyServiceError> {
        let model = VirtualKeyRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(VirtualKeyServiceError::NotFound)
    }

    /// Delete the authorizations of `policy_ids` from virtual key `id`, return
    /// the number of deleted rows. Missing authorizations are ignored.
    pub async fn delete_router_policies(
        &self,
        id: HyUuid,
        policy_ids: &[HyUuid],
    ) -> Result<u64, VirtualKeyServiceError> {
        self.get(id).await?;
        Ok(VirtualKeyRouterPolicyRepo::delete_many_pairs(self.db, id, policy_ids).await?)
    }

    /// Delete the authorization of router policy `policy_id` from virtual key
    /// `id`.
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

    /// Create a virtual key named `name` with `priority`, an optional
    /// client-provided `key` and an optional `quota`; a `sk-dl-<uuid>` key is
    /// generated when it is omitted. The new key is enabled.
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
