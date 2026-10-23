use actix_cloud::anyhow::{self, Result};
use actix_cloud_extra::{HyUuid, macros::default_repo};
use sea_orm::{ActiveValue::Set, DbErr, prelude::*};

use crate::core::entity::virtual_keys;

pub(super) struct VirtualKeyRepo;

#[default_repo(virtual_keys)]
impl VirtualKeyRepo {
    /// Find virtual key `name`, return the model.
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

    /// Find virtual key `key`, return the model.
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

    /// Create a new enabled virtual key.
    /// If the name or key already exists, the database returns an error.
    pub async fn create<C>(db: &C, name: &str, key: &str) -> Result<virtual_keys::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        virtual_keys::ActiveModel {
            name: Set(name.to_owned()),
            key: Set(key.to_owned()),
            enable: Set(true),
            ..Default::default()
        }
        .insert(db)
        .await
    }

    /// Update the name and/or enable state of virtual key `id`, return the
    /// updated model.
    /// If the new name already exists, the database returns an error.
    pub async fn update<C>(
        db: &C,
        id: HyUuid,
        name: Option<&str>,
        enable: Option<bool>,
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
        if let Some(enable) = enable {
            vkey.enable = Set(enable);
        }
        vkey.update(db).await
    }

    /// Delete virtual key `id`, return the deleted model, or `None` when it
    /// does not exist.
    pub async fn delete<C>(db: &C, id: HyUuid) -> Result<Option<virtual_keys::Model>, DbErr>
    where
        C: ConnectionTrait,
    {
        virtual_keys::Entity::delete_by_id(id)
            .exec_with_returning(db)
            .await
    }

    /// Delete every virtual key in `ids`, return the deleted models.
    /// Missing ids are ignored.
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
