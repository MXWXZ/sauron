use std::sync::Arc;

use actix_cloud::{actix_web::rt::spawn, memorydb::MemoryDB, tracing::warn};
use actix_cloud_extra::HyUuid;
use sea_orm::DatabaseConnection;

use crate::core::{
    entity::upstream_mcps,
    route_cache::{self, should_update_last_error},
};

/// Best-effort writer of an upstream MCP's `last_error`. Records only the first
/// upstream failure until a successful forward clears it.
pub(super) struct LastErrorRecorder {
    db: DatabaseConnection,
    memorydb: Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    upstream_name: String,
    last_error: Option<String>,
    recorded: bool,
}

impl LastErrorRecorder {
    pub(super) fn new(
        db: DatabaseConnection,
        memorydb: Arc<dyn MemoryDB>,
        upstream: &upstream_mcps::Model,
    ) -> Self {
        Self {
            db,
            memorydb,
            upstream_id: upstream.id,
            upstream_name: upstream.name.clone(),
            last_error: upstream.last_error.clone(),
            recorded: false,
        }
    }

    /// Record an upstream forwarding failure.
    pub(super) fn error(&mut self, error: impl Into<String>) {
        self.record(Some(error.into()));
    }

    /// Clear the previous error after a successful forward.
    pub(super) fn success(&mut self) {
        self.record(None);
    }

    fn record(&mut self, error: Option<String>) {
        if self.recorded {
            return;
        }
        self.recorded = true;
        if !should_update_last_error(&self.last_error, &error) {
            return;
        }
        let db = self.db.clone();
        let memorydb = self.memorydb.clone();
        let id = self.upstream_id;
        let name = self.upstream_name.clone();
        drop(spawn(async move {
            if let Err(err) = route_cache::set_mcp_last_error(&db, &memorydb, id, error).await {
                warn!(
                    upstream = %name,
                    error = %err,
                    "failed to update upstream MCP last_error"
                );
            }
        }));
    }
}
