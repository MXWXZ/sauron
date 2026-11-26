use actix_cloud_extra::{HyUuid, macros::default_repo};
use anyhow::Result;
use sea_orm::{
    ActiveValue::{NotSet, Set},
    DbErr,
    prelude::*,
};

use crate::core::{
    LAST_ERROR_UNKNOWN,
    entity::router_policies,
    router_policy::{RouterPolicyCreateReqData, RouterPolicyUpdateReqData},
};

pub(super) struct RouterPolicyRepo;

impl From<RouterPolicyUpdateReqData> for router_policies::ActiveModel {
    fn from(data: RouterPolicyUpdateReqData) -> Self {
        Self {
            name: data.name.map_or(NotSet, Set),
            priority: data.priority.map_or(NotSet, Set),
            model_schema: data.model_schema.map_or(NotSet, Set),
            condition: data.condition.map_or(NotSet, Set),
            policy: data.policy.map_or(NotSet, Set),
            conversion: data.conversion.map_or(NotSet, Set),
            enable: data.enable.map_or(NotSet, Set),
            ..Default::default()
        }
    }
}

#[default_repo(router_policies)]
impl RouterPolicyRepo {
    pub async fn find_by_name<C>(db: &C, name: &str) -> Result<Option<router_policies::Model>>
    where
        C: ConnectionTrait,
    {
        router_policies::Entity::find()
            .filter(router_policies::COLUMN.name.eq(name))
            .one(db)
            .await
            .map_err(Into::into)
    }

    pub async fn find_by_ids<C>(db: &C, ids: &[HyUuid]) -> Result<Vec<router_policies::Model>>
    where
        C: ConnectionTrait,
    {
        router_policies::Entity::find()
            .filter(router_policies::COLUMN.id.is_in(ids.iter().copied()))
            .all(db)
            .await
            .map_err(Into::into)
    }

    pub async fn create<C>(
        db: &C,
        data: RouterPolicyCreateReqData,
    ) -> Result<router_policies::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        router_policies::ActiveModel {
            name: Set(data.name),
            priority: Set(data.priority),
            model_schema: Set(data.model_schema),
            condition: Set(data.condition),
            policy: Set(data.policy),
            conversion: Set(data.conversion),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    pub async fn update<C>(
        db: &C,
        id: HyUuid,
        data: RouterPolicyUpdateReqData,
    ) -> Result<router_policies::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        let mut policy = router_policies::ActiveModel::from(data);
        policy.id = Set(id);
        policy.last_error = Set(Some(LAST_ERROR_UNKNOWN.to_owned()));
        policy.update(db).await
    }

    pub async fn update_last_error<C>(
        db: &C,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<router_policies::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        router_policies::ActiveModel {
            id: Set(id),
            last_error: Set(last_error),
            ..Default::default()
        }
        .update(db)
        .await
    }

    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<router_policies::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        router_policies::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    pub async fn delete_many<C>(db: &C, ids: &[HyUuid]) -> Result<u64, DbErr>
    where
        C: ConnectionTrait,
    {
        router_policies::Entity::delete_many()
            .filter(router_policies::COLUMN.id.is_in(ids.iter().copied()))
            .exec(db)
            .await
            .map(|result| result.rows_affected)
    }
}
