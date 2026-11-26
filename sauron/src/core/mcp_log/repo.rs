use actix_cloud_extra::macros::default_repo;
use sea_orm::prelude::*;

use crate::core::entity::mcp_logs;

pub(super) struct McpLogRepo;

#[default_repo(mcp_logs)]
impl McpLogRepo {}
