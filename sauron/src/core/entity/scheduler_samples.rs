use actix_cloud_extra::HyUuid;
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

/// One per-minute scheduler load sample of an upstream LLM.
#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "scheduler_samples")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub upstream_llm_id: HyUuid,
    /// Occupied scheduler slots at the sample time.
    pub in_flight: i32,
    /// Attempts waiting for a scheduler slot at the sample time.
    pub queued: i32,
    /// Total scheduler slots at the sample time; `0` means unlimited.
    pub concurrency: i32,
    pub created_at: DateTimeUtc,
}

impl ActiveModelBehavior for ActiveModel {}
