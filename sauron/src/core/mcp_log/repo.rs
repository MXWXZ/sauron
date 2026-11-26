use actix_cloud_extra::macros::default_repo;
use sea_orm::{ActiveValue::Set, prelude::*};

use crate::core::{entity::mcp_logs, mcp_log::McpLogCreate};

pub(super) struct McpLogRepo;

#[default_repo(mcp_logs)]
impl McpLogRepo {
    pub async fn create<C>(db: &C, data: McpLogCreate) -> Result<mcp_logs::Model, DbErr>
    where
        C: ConnectionTrait,
    {
        mcp_logs::ActiveModel {
            upstream_mcp_id: Set(data.upstream_mcp_id),
            upstream_mcp_name: Set(data.upstream_mcp_name),
            virtual_key_id: Set(data.virtual_key_id),
            virtual_key_name: Set(data.virtual_key_name),
            session_id: Set(data.session_id),
            tool_name: Set(data.tool_name),
            http_code: Set(data.http_code),
            jsonrpc_code: Set(data.jsonrpc_code),
            tool_is_error: Set(data.tool_is_error),
            error: Set(data.error),
            duration_ms: Set(data.duration_ms),
            client_ip: Set(data.client_ip),
            user_agent: Set(data.user_agent),
            ..Default::default()
        }
        .insert(db)
        .await
    }
}
