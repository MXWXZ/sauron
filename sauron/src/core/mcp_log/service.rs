use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use sea_orm::{
    ColumnTrait, ConnectionTrait, Order,
    sea_query::{Expr, ExprTrait, SimpleExpr, Value},
};

use crate::core::{
    entity::mcp_logs,
    ilike_term,
    mcp_log::{McpLogCreate, McpLogListQuery, repo::McpLogRepo},
};

#[derive(Debug, thiserror::Error)]
pub enum McpLogServiceError {
    #[error("MCP log not found")]
    NotFound,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct McpLogService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> McpLogService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// List MCP logs, newest first by default.
    pub async fn list(
        &self,
        filter: McpLogListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<mcp_logs::Model>, u64), McpLogServiceError> {
        let cond = list_condition(filter).add_page(page);
        Ok(McpLogRepo::find(self.db, cond)
            .await
            .map_err(anyhow::Error::from)?)
    }

    pub async fn get(&self, id: HyUuid) -> Result<mcp_logs::Model, McpLogServiceError> {
        McpLogRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(McpLogServiceError::NotFound)
    }

    /// Persist one forwarded tool call log.
    pub async fn create(&self, data: McpLogCreate) -> Result<mcp_logs::Model, McpLogServiceError> {
        McpLogRepo::create(self.db, data)
            .await
            .map_err(|err| McpLogServiceError::Other(err.into()))
    }
}

/// Build the filter and sort condition shared by the list endpoint.
fn list_condition(filter: McpLogListQuery) -> Condition {
    let filter = filter.normalized();
    let mut cond = Condition::new_all();
    if let Some(id) = filter.upstream_mcp_id {
        cond = cond.add(mcp_logs::Column::UpstreamMcpId.eq(id));
    }
    if let Some(id) = filter.virtual_key_id {
        cond = cond.add(mcp_logs::Column::VirtualKeyId.eq(id));
    }
    if let Some(tools) = &filter.tool_name {
        cond = cond.add(mcp_logs::Column::ToolName.is_in(tools.iter().cloned()));
    }
    if let Some(expected) = filter.error {
        cond = cond.add(error_condition(expected));
    }
    if let Some(from) = filter.from {
        cond = cond.add(mcp_logs::Column::CreatedAt.gte(from));
    }
    if let Some(to) = filter.to {
        cond = cond.add(mcp_logs::Column::CreatedAt.lte(to));
    }
    if let Some(session_id) = &filter.session_id {
        cond = cond.add(ilike_term(&mcp_logs::Column::SessionId, session_id));
    }
    if let Some(client_ip) = &filter.client_ip {
        cond = cond.add(ilike_term(&mcp_logs::Column::ClientIp, client_ip));
    }
    let cond = cond.parse_sort_option(
        &filter.sort,
        vec![
            mcp_logs::Column::CreatedAt.into(),
            mcp_logs::Column::DurationMs.into(),
        ],
    );
    // Keep the default order when no valid sort was requested.
    if cond.order.is_empty() {
        cond.add_sort(mcp_logs::Column::CreatedAt.into_expr(), Order::Desc)
    } else {
        cond
    }
}

/// `TRUE` as a SQL literal so `IS NOT` does not bind it as a parameter.
fn true_literal() -> Expr {
    Expr::Constant(Value::Bool(Some(true)))
}

/// Predicate of a successful tool call: a 2xx HTTP status, no JSON-RPC error,
/// a tool result not marked `isError`, and no recorded error text. A missing
/// `tool_is_error` (the client disconnected before a result arrived) is not an
/// error.
pub(crate) fn success_condition() -> SimpleExpr {
    mcp_logs::Column::HttpCode
        .is_not_null()
        .and(mcp_logs::Column::HttpCode.between(200, 299))
        .and(mcp_logs::Column::JsonrpcCode.is_null())
        .and(
            mcp_logs::Column::ToolIsError
                .into_expr()
                .is_not(true_literal()),
        )
        .and(mcp_logs::Column::Error.is_null())
}

/// A call succeeds only with a 2xx HTTP status, no JSON-RPC error, a tool
/// result that is not marked `isError`, and no recorded error text; everything
/// else, including a missing HTTP status, is an error.
fn error_condition(expected: bool) -> SimpleExpr {
    let success = success_condition();
    if expected {
        // `IS NOT $n` is invalid PostgreSQL, so the literal must not be bound.
        success.is_not(true_literal())
    } else {
        success
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::sea_query::{Alias, PostgresQueryBuilder, Query};

    use super::*;

    fn render(filter: McpLogListQuery) -> String {
        let cond = list_condition(filter);
        let mut query = Query::select();
        query
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .cond_where(cond.cond);
        for (expr, order) in cond.order {
            query.order_by_expr(expr, order);
        }
        query.to_string(PostgresQueryBuilder)
    }

    #[test]
    fn list_condition_applies_filters() {
        let sql = render(McpLogListQuery {
            upstream_mcp_id: Some(HyUuid::new()),
            virtual_key_id: Some(HyUuid::new()),
            tool_name: Some(vec!["read_file".to_owned(), "write_file".to_owned()]),
            from: actix_cloud::chrono::DateTime::from_timestamp(1, 0),
            to: actix_cloud::chrono::DateTime::from_timestamp(2, 0),
            session_id: Some("sid".to_owned()),
            client_ip: Some("1.2.3.4".to_owned()),
            sort: None,
            ..Default::default()
        });

        for expected in [
            r#""upstream_mcp_id" = "#,
            r#""virtual_key_id" = "#,
            r#""tool_name" IN"#,
            r#""created_at" >="#,
            r#""created_at" <="#,
            r#""session_id" ILIKE"#,
            r#""client_ip" ILIKE"#,
        ] {
            assert!(sql.contains(expected), "missing {expected}: {sql}");
        }
        assert!(
            sql.contains(r#"ORDER BY "mcp_logs"."created_at" DESC"#),
            "missing default sort: {sql}"
        );
    }

    #[test]
    fn error_filter_uses_the_strict_success_definition() {
        let success = render(McpLogListQuery {
            error: Some(false),
            ..Default::default()
        });
        for expected in [
            r#""http_code" IS NOT NULL"#,
            r#""http_code" BETWEEN"#,
            r#""jsonrpc_code" IS NULL"#,
            r#""tool_is_error" IS NOT TRUE"#,
            r#""error" IS NULL"#,
        ] {
            assert!(success.contains(expected), "missing {expected}: {success}");
        }

        let error = render(McpLogListQuery {
            error: Some(true),
            ..Default::default()
        });
        for expected in [
            "IS NOT TRUE",
            r#""http_code" IS NOT NULL"#,
            r#""http_code" BETWEEN"#,
            r#""jsonrpc_code" IS NULL"#,
            r#""tool_is_error" IS NOT TRUE"#,
            r#""error" IS NULL"#,
        ] {
            assert!(error.contains(expected), "missing {expected}: {error}");
        }
    }

    #[test]
    fn error_filter_keeps_is_not_true_as_a_literal() {
        let cond = list_condition(McpLogListQuery {
            error: Some(true),
            ..Default::default()
        });
        let mut query = Query::select();
        query
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .cond_where(cond.cond);
        let (sql, values) = query.build(PostgresQueryBuilder);

        assert!(sql.contains("IS NOT TRUE"), "{sql}");
        assert!(!sql.contains("IS NOT $"), "{sql}");
        // 200 and 299; TRUE and the NULL checks are literals.
        assert_eq!(values.0.len(), 2, "{sql}");
    }

    #[test]
    fn sorts_by_duration_ms() {
        let ascending = render(McpLogListQuery {
            sort: Some("duration_ms".to_owned()),
            ..Default::default()
        });
        assert!(
            ascending.contains(r#"ORDER BY "duration_ms" ASC"#),
            "{ascending}"
        );

        let descending = render(McpLogListQuery {
            sort: Some("-duration_ms".to_owned()),
            ..Default::default()
        });
        assert!(
            descending.contains(r#"ORDER BY "duration_ms" DESC"#),
            "{descending}"
        );

        let fallback = render(McpLogListQuery {
            sort: Some("bogus".to_owned()),
            ..Default::default()
        });
        assert!(
            fallback.contains(r#"ORDER BY "mcp_logs"."created_at" DESC"#),
            "{fallback}"
        );
    }
}
