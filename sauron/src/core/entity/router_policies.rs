use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

use super::ModelSchemas;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "router_policies")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// Unique evaluation priority.
    pub priority: i32,
    /// Model schemas supported by the policy, keyed by model id.
    #[sea_orm(column_type = "JsonBinary")]
    pub model_schema: ModelSchemas,
    /// CEL condition expression.
    pub condition: String,
    /// CEL policy expression.
    pub policy: String,
    pub enable: bool,
    /// Error of the most recent evaluation, `None` when it succeeded.
    pub last_error: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}
