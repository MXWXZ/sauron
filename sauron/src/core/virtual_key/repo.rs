use actix_cloud_extra::{HyUuid, api::Condition, macros::default_repo};
use anyhow::Result;
use sea_orm::{ActiveValue::Set, DbErr, QuerySelect, QueryTrait, prelude::*};

use crate::core::entity::{
    billing::VirtualKeyQuota, router_policies, virtual_key_router_policies, virtual_keys,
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
