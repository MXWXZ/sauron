use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, api::PaginationParam};
use anyhow::Result;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult, Order, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Select,
    sea_query::{Expr, ExprTrait, SimpleExpr},
};

use super::repo::{GroupFilter, parse_sorts, select_latency};
use crate::core::{
    entity::mcp_logs,
    ilike_expr, ilike_id, ilike_query,
    mcp_log::service::success_condition,
    statistics::{EffectiveGrain, McpSeriesGroupBy, McpStatisticsMetrics, StatisticsLatencyStats},
};

const UPSTREAM_NAME: &str = "MAX(mcp_logs.upstream_mcp_name)";
const VIRTUAL_KEY_NAME: &str = "MAX(mcp_logs.virtual_key_name)";
const TOOL_NAME: &str = "MAX(mcp_logs.upstream_mcp_name || '.' || mcp_logs.tool_name)";
const LATENCY_SORT: &str = "COALESCE(AVG(mcp_logs.duration_ms), 0)";

fn success_rate_expr() -> SimpleExpr {
    SimpleExpr::cust_with_exprs(
        "(COUNT(*) FILTER (WHERE $1))::float8 / NULLIF(COUNT(*), 0)",
        [success_condition()],
    )
}

fn range_condition(from: DateTime<Utc>, to: DateTime<Utc>) -> Condition {
    Condition::all()
        .add(mcp_logs::Column::CreatedAt.gte(from))
        .add(mcp_logs::Column::CreatedAt.lt(to))
}

/// Restrict groups to currently enabled upstream MCPs or virtual keys.
fn enabled_condition(kind: GroupKind) -> SimpleExpr {
    match kind {
        GroupKind::Upstream | GroupKind::Tool => Expr::cust(
            "mcp_logs.upstream_mcp_id IN \
             (SELECT id FROM upstream_mcps WHERE enable = TRUE)",
        ),
        GroupKind::VirtualKey => Expr::cust(
            "mcp_logs.virtual_key_id IN \
             (SELECT id FROM virtual_keys WHERE enable = TRUE)",
        ),
    }
}

/// Append the shared MCP aggregate columns to a grouped or ungrouped query.
fn select_metrics(mut query: Select<mcp_logs::Entity>) -> Select<mcp_logs::Entity> {
    query = query
        .column_as(Expr::cust("COUNT(*)"), "requests")
        .column_as(
            SimpleExpr::cust_with_exprs("COUNT(*) FILTER (WHERE $1)", [success_condition()]),
            "success_requests",
        );
    select_latency(query, "mcp_logs", "duration_ms", "latency")
}

/// Aggregate row shared by every MCP statistics query.
#[derive(Debug, FromQueryResult)]
pub(super) struct MetricsRow {
    requests: i64,
    success_requests: i64,
    latency_avg_ms: Option<f64>,
    latency_p50_ms: Option<f64>,
    latency_p95_ms: Option<f64>,
    latency_p99_ms: Option<f64>,
}

impl MetricsRow {
    pub(super) fn into_metrics(self) -> McpStatisticsMetrics {
        McpStatisticsMetrics {
            requests: self.requests,
            success_rate: (self.requests > 0)
                .then(|| self.success_requests as f64 / self.requests as f64),
            latency: StatisticsLatencyStats {
                avg_ms: self.latency_avg_ms,
                p50_ms: self.latency_p50_ms,
                p95_ms: self.latency_p95_ms,
                p99_ms: self.latency_p99_ms,
            },
        }
    }
}

/// Aggregate row grouped by upstream MCP, virtual key or tool.
#[derive(Debug, FromQueryResult)]
pub(super) struct GroupRow {
    id: Option<HyUuid>,
    name: Option<String>,
    tool: Option<String>,
    #[sea_orm(nested(prefix = ""))]
    metrics: MetricsRow,
}

impl GroupRow {
    pub(super) fn into_parts(
        self,
    ) -> (
        Option<HyUuid>,
        Option<String>,
        Option<String>,
        McpStatisticsMetrics,
    ) {
        (self.id, self.name, self.tool, self.metrics.into_metrics())
    }
}

/// One aggregate row of the MCP series query.
#[derive(Debug, FromQueryResult)]
pub(super) struct SeriesRow {
    bucket: DateTime<Utc>,
    id: Option<HyUuid>,
    name: Option<String>,
    #[sea_orm(nested(prefix = ""))]
    metrics: MetricsRow,
}

impl SeriesRow {
    pub(super) fn into_parts(
        self,
    ) -> (
        DateTime<Utc>,
        Option<HyUuid>,
        Option<String>,
        McpStatisticsMetrics,
    ) {
        (self.bucket, self.id, self.name, self.metrics.into_metrics())
    }
}

fn summary_query(from: DateTime<Utc>, to: DateTime<Utc>) -> Select<mcp_logs::Entity> {
    select_metrics(
        mcp_logs::Entity::find()
            .select_only()
            .filter(range_condition(from, to)),
    )
}

pub(super) async fn summary<C>(db: &C, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<MetricsRow>
where
    C: ConnectionTrait,
{
    summary_query(from, to)
        .into_model::<MetricsRow>()
        .one(db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("MCP statistics aggregate returned no row"))
}

/// Grouping dimension of the MCP grouped endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroupKind {
    Upstream,
    VirtualKey,
    /// Groups by `(upstream MCP, tool)`; the name is `<mcp>.<tool>`.
    Tool,
}

/// `HAVING` clause implementing the group name and id search.
fn name_having(kind: GroupKind, q: Option<&str>) -> Option<SimpleExpr> {
    let q = q?;
    ilike_query(q, |term| match kind {
        GroupKind::Upstream => ilike_expr(Expr::cust(UPSTREAM_NAME), term)
            .or(ilike_id(&mcp_logs::Column::UpstreamMcpId, term)),
        GroupKind::VirtualKey => ilike_expr(Expr::cust(VIRTUAL_KEY_NAME), term)
            .or(ilike_id(&mcp_logs::Column::VirtualKeyId, term)),
        GroupKind::Tool => ilike_expr(Expr::cust(TOOL_NAME), term),
    })
}

/// Parse the `sort` parameter into whitelisted aggregate orderings. Unknown
/// fields are ignored; an empty result means no ordering at all.
fn group_sorts(sort: Option<&str>) -> Vec<(SimpleExpr, Order)> {
    parse_sorts(sort, |name| match name {
        "requests" => Some(Expr::cust("COUNT(*)")),
        "success_rate" => Some(success_rate_expr()),
        "latency" => Some(Expr::cust(LATENCY_SORT)),
        _ => None,
    })
}

fn apply_group_sort(
    mut query: Select<mcp_logs::Entity>,
    kind: GroupKind,
    sort: Option<&str>,
) -> Select<mcp_logs::Entity> {
    let sorts = group_sorts(sort);
    let has_sort = !sorts.is_empty();
    for (expr, order) in sorts {
        query = query.order_by(expr, order);
    }
    if has_sort {
        // Keep pagination deterministic when the requested sort has ties.
        query = match kind {
            GroupKind::Upstream => query.order_by_asc(mcp_logs::Column::UpstreamMcpId),
            GroupKind::VirtualKey => query.order_by_asc(mcp_logs::Column::VirtualKeyId),
            GroupKind::Tool => query
                .order_by_asc(mcp_logs::Column::UpstreamMcpId)
                .order_by_asc(mcp_logs::Column::ToolName),
        };
    }
    query
}

fn group_base(kind: GroupKind, filter: &GroupFilter<'_>) -> Select<mcp_logs::Entity> {
    let mut query = mcp_logs::Entity::find()
        .select_only()
        .filter(range_condition(filter.from, filter.to))
        .filter(enabled_condition(kind));
    query = match kind {
        GroupKind::Upstream => query
            .column_as(mcp_logs::Column::UpstreamMcpId, "id")
            .column_as(Expr::cust(UPSTREAM_NAME), "name")
            .column_as(Expr::cust("NULL::varchar"), "tool")
            .group_by(mcp_logs::Column::UpstreamMcpId),
        GroupKind::VirtualKey => query
            .column_as(mcp_logs::Column::VirtualKeyId, "id")
            .column_as(Expr::cust(VIRTUAL_KEY_NAME), "name")
            .column_as(Expr::cust("NULL::varchar"), "tool")
            .group_by(mcp_logs::Column::VirtualKeyId),
        GroupKind::Tool => query
            .column_as(mcp_logs::Column::UpstreamMcpId, "id")
            .column_as(Expr::cust(TOOL_NAME), "name")
            .column_as(mcp_logs::Column::ToolName, "tool")
            .group_by(mcp_logs::Column::UpstreamMcpId)
            .group_by(mcp_logs::Column::ToolName),
    };
    if let Some(having) = name_having(kind, filter.q) {
        query = query.having(having);
    }
    query
}

fn group_page_query(kind: GroupKind, filter: &GroupFilter<'_>) -> Select<mcp_logs::Entity> {
    select_metrics(apply_group_sort(
        group_base(kind, filter),
        kind,
        filter.sort,
    ))
}

pub(super) async fn groups<C>(
    db: &C,
    kind: GroupKind,
    filter: &GroupFilter<'_>,
    page: &PaginationParam,
) -> Result<(Vec<GroupRow>, u64)>
where
    C: ConnectionTrait,
{
    let (total, rows) = actix_cloud::tokio::try_join!(
        group_base(kind, filter).count(db),
        group_page_query(kind, filter)
            .limit(page.size)
            .offset(page.left())
            .into_model::<GroupRow>()
            .all(db),
    )?;
    Ok((rows, total))
}

fn series_grouped(
    query: Select<mcp_logs::Entity>,
    id: mcp_logs::Column,
    name_expr: &'static str,
) -> Select<mcp_logs::Entity> {
    query
        .column_as(id, "id")
        .column_as(Expr::cust(name_expr), "name")
        .group_by(Expr::cust("\"bucket\""))
        .group_by(id)
}

fn series_query(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    group_by: McpSeriesGroupBy,
    id: Option<HyUuid>,
    tool: Option<&str>,
) -> Select<mcp_logs::Entity> {
    let bucket_expr = Expr::cust_with_values(
        format!(
            "date_bin('{}', mcp_logs.created_at, $1)",
            grain.sql_interval()
        ),
        [from],
    );
    let mut query = mcp_logs::Entity::find()
        .select_only()
        .column_as(bucket_expr, "bucket")
        .filter(range_condition(from, to));
    if let Some(kind) = match group_by {
        McpSeriesGroupBy::None => None,
        McpSeriesGroupBy::Upstream => Some(GroupKind::Upstream),
        McpSeriesGroupBy::VirtualKey => Some(GroupKind::VirtualKey),
        McpSeriesGroupBy::Tool => Some(GroupKind::Tool),
    } {
        query = query.filter(enabled_condition(kind));
    }
    query = match (group_by, id) {
        (McpSeriesGroupBy::Upstream, Some(id)) => {
            query.filter(mcp_logs::Column::UpstreamMcpId.eq(id))
        }
        (McpSeriesGroupBy::VirtualKey, Some(id)) => {
            query.filter(mcp_logs::Column::VirtualKeyId.eq(id))
        }
        (McpSeriesGroupBy::Tool, Some(id)) => query.filter(mcp_logs::Column::UpstreamMcpId.eq(id)),
        _ => query,
    };
    if group_by == McpSeriesGroupBy::Tool
        && let Some(tool) = tool
    {
        query = query.filter(mcp_logs::Column::ToolName.eq(tool));
    }
    let query = match group_by {
        McpSeriesGroupBy::None => query
            .column_as(Expr::cust("NULL::uuid"), "id")
            .column_as(Expr::cust("NULL::varchar"), "name")
            .group_by(Expr::cust("\"bucket\"")),
        McpSeriesGroupBy::Upstream => {
            series_grouped(query, mcp_logs::Column::UpstreamMcpId, UPSTREAM_NAME)
        }
        McpSeriesGroupBy::VirtualKey => {
            series_grouped(query, mcp_logs::Column::VirtualKeyId, VIRTUAL_KEY_NAME)
        }
        McpSeriesGroupBy::Tool => query
            .column_as(Expr::cust("NULL::uuid"), "id")
            .column_as(Expr::cust(TOOL_NAME), "name")
            .group_by(Expr::cust("\"bucket\""))
            .group_by(mcp_logs::Column::UpstreamMcpId)
            .group_by(mcp_logs::Column::ToolName),
    };
    let query = select_metrics(query).order_by_asc(Expr::cust("\"bucket\""));
    match group_by {
        McpSeriesGroupBy::None | McpSeriesGroupBy::Tool => query,
        McpSeriesGroupBy::Upstream => query.order_by_asc(mcp_logs::Column::UpstreamMcpId),
        McpSeriesGroupBy::VirtualKey => query.order_by_asc(mcp_logs::Column::VirtualKeyId),
    }
}

pub(super) async fn series<C>(
    db: &C,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    group_by: McpSeriesGroupBy,
    id: Option<HyUuid>,
    tool: Option<&str>,
) -> Result<Vec<SeriesRow>>
where
    C: ConnectionTrait,
{
    Ok(series_query(from, to, grain, group_by, id, tool)
        .into_model::<SeriesRow>()
        .all(db)
        .await?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use actix_cloud::chrono::TimeZone;
    use actix_cloud::tokio;
    use sea_orm::{DbBackend, MockDatabase, QueryTrait, Value};

    use super::*;

    fn window() -> (DateTime<Utc>, DateTime<Utc>) {
        (
            Utc.with_ymd_and_hms(2026, 11, 25, 16, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 11, 26, 9, 0, 0).unwrap(),
        )
    }

    fn filter<'a>(
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        q: Option<&'a str>,
        sort: Option<&'a str>,
    ) -> GroupFilter<'a> {
        GroupFilter { from, to, q, sort }
    }

    fn latency_values(
        row: &mut BTreeMap<String, Value>,
        avg: Option<f64>,
        p50: Option<f64>,
        p95: Option<f64>,
        p99: Option<f64>,
    ) {
        row.insert("latency_avg_ms".to_owned(), Value::Double(avg));
        row.insert("latency_p50_ms".to_owned(), Value::Double(p50));
        row.insert("latency_p95_ms".to_owned(), Value::Double(p95));
        row.insert("latency_p99_ms".to_owned(), Value::Double(p99));
    }

    #[test]
    fn normal_summary_sql() {
        let (from, to) = window();
        let sql = summary_query(from, to).build(DbBackend::Postgres).sql;
        assert!(sql.contains("COUNT(*) AS \"requests\""));
        assert!(sql.contains("COUNT(*) FILTER (WHERE \"mcp_logs\".\"http_code\" IS NOT NULL"));
        assert!(sql.contains("\"mcp_logs\".\"jsonrpc_code\" IS NULL"));
        assert!(sql.contains("\"mcp_logs\".\"tool_is_error\" IS NOT TRUE"));
        assert!(sql.contains("\"mcp_logs\".\"error\" IS NULL"));
        assert!(sql.contains("AVG(mcp_logs.duration_ms)::float8"));
        assert!(sql.contains("AS \"latency_p50_ms\""));
        assert!(sql.contains("AS \"latency_p99_ms\""));
        assert!(sql.contains("percentile_cont(0.95::float8)"));
        assert!(sql.contains("\"mcp_logs\".\"created_at\" >= $"));
        assert!(sql.contains("\"mcp_logs\".\"created_at\" < $"));
    }

    #[test]
    fn normal_tools_sql_groups_by_mcp_and_tool() {
        let (from, to) = window();
        let sql = group_page_query(GroupKind::Tool, &filter(from, to, Some("read"), None))
            .limit(10)
            .offset(20)
            .build(DbBackend::Postgres)
            .sql;
        assert!(
            sql.contains("MAX(mcp_logs.upstream_mcp_name || '.' || mcp_logs.tool_name)) ILIKE"),
            "{sql}"
        );
        assert!(
            sql.contains("\"mcp_logs\".\"upstream_mcp_id\" AS \"id\""),
            "{sql}"
        );
        assert!(
            sql.contains("\"mcp_logs\".\"tool_name\" AS \"tool\""),
            "{sql}"
        );
        assert!(
            sql.contains("GROUP BY \"mcp_logs\".\"upstream_mcp_id\", \"mcp_logs\".\"tool_name\""),
            "{sql}"
        );
        assert!(
            sql.contains(
                "mcp_logs.upstream_mcp_id IN (SELECT id FROM upstream_mcps WHERE enable = TRUE)"
            ),
            "{sql}"
        );
        assert!(sql.contains("LIMIT $"), "{sql}");
        assert!(sql.contains("OFFSET $"), "{sql}");
        assert!(!sql.contains("ORDER BY COUNT(*)"), "{sql}");
    }

    #[test]
    fn normal_group_sort_sql() {
        let (from, to) = window();
        let sql = group_page_query(
            GroupKind::Tool,
            &filter(from, to, None, Some("-requests,latency")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(sql.contains("ORDER BY COUNT(*) DESC"), "{sql}");
        assert!(
            sql.contains("ORDER BY COUNT(*) DESC, COALESCE(AVG(mcp_logs.duration_ms), 0) ASC"),
            "{sql}"
        );
        assert!(
            sql.contains("\"mcp_logs\".\"upstream_mcp_id\" ASC, \"mcp_logs\".\"tool_name\" ASC"),
            "{sql}"
        );

        let sql = group_page_query(
            GroupKind::Upstream,
            &filter(from, to, None, Some("success_rate")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("COUNT(*) FILTER (WHERE \"mcp_logs\".\"http_code\" IS NOT NULL"),
            "{sql}"
        );
        assert!(sql.contains("NULLIF(COUNT(*), 0) ASC"), "{sql}");
        assert!(
            sql.contains(
                "mcp_logs.upstream_mcp_id IN (SELECT id FROM upstream_mcps WHERE enable = TRUE)"
            ),
            "{sql}"
        );

        let sql = group_page_query(GroupKind::VirtualKey, &filter(from, to, None, None))
            .build(DbBackend::Postgres)
            .sql;
        assert!(
            sql.contains(
                "mcp_logs.virtual_key_id IN (SELECT id FROM virtual_keys WHERE enable = TRUE)"
            ),
            "{sql}"
        );
    }

    #[test]
    fn normal_series_sql_groups_by_bucket_alias() {
        let (from, to) = window();
        let id = HyUuid::new();
        let grain = EffectiveGrain {
            grain: crate::core::statistics::StatisticsGrain::Minute,
            factor: 1,
        };
        let sql = series_query(from, to, grain, McpSeriesGroupBy::Upstream, Some(id), None)
            .build(DbBackend::Postgres)
            .sql;
        assert!(
            sql.contains("date_bin('1 minute', mcp_logs.created_at, $1) AS \"bucket\""),
            "{sql}"
        );
        assert!(sql.contains("\"upstream_mcp_id\" = $"), "{sql}");
        assert!(
            sql.contains(
                "mcp_logs.upstream_mcp_id IN (SELECT id FROM upstream_mcps WHERE enable = TRUE)"
            ),
            "{sql}"
        );
        assert!(
            sql.contains("GROUP BY \"bucket\", \"mcp_logs\".\"upstream_mcp_id\""),
            "{sql}"
        );
        assert!(
            sql.contains("ORDER BY \"bucket\" ASC, \"mcp_logs\".\"upstream_mcp_id\" ASC"),
            "{sql}"
        );

        let sql = series_query(
            from,
            to,
            grain,
            McpSeriesGroupBy::VirtualKey,
            Some(id),
            None,
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(sql.contains("\"virtual_key_id\" = $"), "{sql}");
        assert!(
            sql.contains(
                "mcp_logs.virtual_key_id IN (SELECT id FROM virtual_keys WHERE enable = TRUE)"
            ),
            "{sql}"
        );

        let sql = series_query(
            from,
            to,
            grain,
            McpSeriesGroupBy::Tool,
            Some(id),
            Some("read_file"),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(sql.contains("\"upstream_mcp_id\" = $"), "{sql}");
        assert!(sql.contains("\"tool_name\" = $"), "{sql}");
        assert!(sql.contains("NULL::uuid"), "{sql}");
        assert!(
            sql.contains("MAX(mcp_logs.upstream_mcp_name || '.' || mcp_logs.tool_name)"),
            "{sql}"
        );
        assert!(
            sql.contains(
                "GROUP BY \"bucket\", \"mcp_logs\".\"upstream_mcp_id\", \"mcp_logs\".\"tool_name\""
            ),
            "{sql}"
        );

        let sql = series_query(
            from,
            to,
            EffectiveGrain {
                grain: crate::core::statistics::StatisticsGrain::Day,
                factor: 2,
            },
            McpSeriesGroupBy::None,
            None,
            None,
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("date_bin('2 days', mcp_logs.created_at, $1)"),
            "{sql}"
        );
        // The overall series includes disabled entities' historical logs.
        assert!(
            !sql.contains("IN (SELECT id FROM upstream_mcps WHERE enable = TRUE)"),
            "{sql}"
        );
        assert!(
            !sql.contains("IN (SELECT id FROM virtual_keys WHERE enable = TRUE)"),
            "{sql}"
        );
    }

    #[actix_cloud::tokio::test]
    async fn normal_summary_decodes_aggregate_row() {
        let (from, to) = window();
        let mut row = BTreeMap::from([
            ("requests".to_owned(), Value::BigInt(Some(10))),
            ("success_requests".to_owned(), Value::BigInt(Some(8))),
        ]);
        latency_values(&mut row, Some(12.5), Some(10.0), Some(40.0), Some(50.0));
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row]])
            .into_connection();
        let metrics = summary(&db, from, to).await.unwrap().into_metrics();
        assert_eq!(metrics.requests, 10);
        assert_eq!(metrics.success_rate, Some(0.8));
        assert_eq!(metrics.latency.avg_ms, Some(12.5));
        assert_eq!(metrics.latency.p50_ms, Some(10.0));
        assert_eq!(metrics.latency.p95_ms, Some(40.0));
        assert_eq!(metrics.latency.p99_ms, Some(50.0));
    }

    #[actix_cloud::tokio::test]
    async fn normal_group_decodes_nested_metrics() {
        let (from, to) = window();
        let upstream_id = HyUuid::new();
        let mut row = BTreeMap::from([
            ("id".to_owned(), Value::Uuid(Some(upstream_id.0))),
            (
                "name".to_owned(),
                Value::String(Some("files.read_file".to_owned())),
            ),
            (
                "tool".to_owned(),
                Value::String(Some("read_file".to_owned())),
            ),
            ("requests".to_owned(), Value::BigInt(Some(4))),
            ("success_requests".to_owned(), Value::BigInt(Some(3))),
        ]);
        latency_values(&mut row, Some(25.0), Some(20.0), Some(35.0), Some(45.0));
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row]])
            .into_connection();
        let rows = group_page_query(GroupKind::Tool, &filter(from, to, None, None))
            .limit(10)
            .offset(0)
            .into_model::<GroupRow>()
            .all(&db)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let (id, name, tool, metrics) = rows.into_iter().next().unwrap().into_parts();
        assert_eq!(id, Some(upstream_id));
        assert_eq!(name.as_deref(), Some("files.read_file"));
        assert_eq!(tool.as_deref(), Some("read_file"));
        assert_eq!(metrics.requests, 4);
        assert_eq!(metrics.success_rate, Some(0.75));
        assert_eq!(metrics.latency.avg_ms, Some(25.0));
        assert_eq!(metrics.latency.p99_ms, Some(45.0));
    }
}
