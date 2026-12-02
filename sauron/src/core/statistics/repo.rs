use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, api::PaginationParam};
use anyhow::Result;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult, Order, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Select,
    prelude::Decimal,
    sea_query::{Expr, ExprTrait, SimpleExpr},
};

use crate::core::{
    entity::{
        billing::Amount,
        request_logs::{self, Status},
    },
    ilike_expr, ilike_id, ilike_query,
    request_log::output_tps,
    statistics::{
        EffectiveGrain, SeriesGroupBy, StatisticsLatency, StatisticsLatencyStats, StatisticsMetrics,
    },
};

/// A request is successful when the client received a 2xx status and no error
/// was recorded. Streaming responses may keep a 2xx status after a failure, so
/// the `error` check is required.
const SUCCESS_REQUESTS: &str = "COUNT(*) FILTER (WHERE request_logs.status_code >= 200 \
     AND request_logs.status_code < 300 AND request_logs.error IS NULL)";
const TOTAL_TOKENS: &str = "COALESCE(SUM(request_logs.total_tokens), 0)";
const COST: &str = "COALESCE(SUM(request_logs.cost), 0::numeric)";
const REQUESTS: &str = "COUNT(*)";
/// Output duration of one request: streaming requests use `output_ms`, while
/// non-streaming requests also include the wait for the first chunk. Keep this
/// aligned with `request_log::Model::output_tps`.
const OUTPUT_DURATION: &str = "request_logs.output_ms + CASE WHEN request_logs.stream THEN 0 \
     ELSE request_logs.ttft_ms END";

/// Rows that can contribute to an output TPS aggregate.
fn timed_output_filter() -> String {
    format!("({OUTPUT_DURATION}) > 0 AND request_logs.output_tokens > 0")
}

/// Aggregate output TPS used to order grouped statistics.
fn output_tps_expr() -> SimpleExpr {
    let timed = timed_output_filter();
    Expr::cust(format!(
        "COALESCE((SUM(request_logs.output_tokens) FILTER (WHERE {timed}))::float8 \
         / NULLIF(SUM({OUTPUT_DURATION}) FILTER (WHERE {timed}), 0), 0)"
    ))
}

fn completed_range(from: DateTime<Utc>, to: DateTime<Utc>) -> Condition {
    Condition::all()
        .add(request_logs::Column::Status.eq(Status::Completed))
        .add(request_logs::Column::CreatedAt.gte(from))
        .add(request_logs::Column::CreatedAt.lt(to))
}

/// Append the shared aggregate columns to a grouped or ungrouped query.
fn select_metrics(mut query: Select<request_logs::Entity>) -> Select<request_logs::Entity> {
    let timed = timed_output_filter();
    query = query
        .column_as(Expr::cust("COUNT(*)"), "requests")
        .column_as(Expr::cust(SUCCESS_REQUESTS), "success_requests")
        .column_as(
            Expr::cust("COALESCE(SUM(request_logs.input_tokens), 0)"),
            "input_tokens",
        )
        .column_as(
            Expr::cust("COALESCE(SUM(request_logs.cached_tokens), 0)"),
            "cached_tokens",
        )
        .column_as(
            Expr::cust("COALESCE(SUM(request_logs.output_tokens), 0)"),
            "output_tokens",
        )
        .column_as(
            Expr::cust(format!(
                "COALESCE(SUM(request_logs.output_tokens) FILTER (WHERE {timed}), 0)"
            )),
            "timed_output_tokens",
        )
        .column_as(
            Expr::cust(format!(
                "COALESCE(SUM({OUTPUT_DURATION}) FILTER (WHERE {timed}), 0)"
            )),
            "timed_output_ms",
        )
        .column_as(Expr::cust(TOTAL_TOKENS), "total_tokens")
        .column_as(Expr::cust(COST), "cost");
    query = select_latency(query, "request_logs", "queue_ms", "queue");
    query = select_latency(query, "request_logs", "ttft_ms", "ttft");
    select_latency(query, "request_logs", "total_ms", "total")
}

/// Append avg/p50/p95/p99 of `<table>.<column>` under `<prefix>_*` output
/// aliases.
pub(super) fn select_latency<E>(
    mut query: Select<E>,
    table: &str,
    column: &str,
    prefix: &str,
) -> Select<E>
where
    E: EntityTrait,
{
    let avg = format!("AVG({table}.{column})::float8");
    query = query.column_as(Expr::cust(avg), format!("{prefix}_avg_ms"));
    for (fraction, stat) in [("0.5", "p50_ms"), ("0.95", "p95_ms"), ("0.99", "p99_ms")] {
        let percentile =
            format!("percentile_cont({fraction}::float8) WITHIN GROUP (ORDER BY {table}.{column})");
        query = query.column_as(Expr::cust(percentile), format!("{prefix}_{stat}"));
    }
    query
}

/// Latency aggregates for the queue, TTFT and total durations.
#[derive(Debug, FromQueryResult)]
struct LatencyRow {
    queue_avg_ms: Option<f64>,
    queue_p50_ms: Option<f64>,
    queue_p95_ms: Option<f64>,
    queue_p99_ms: Option<f64>,
    ttft_avg_ms: Option<f64>,
    ttft_p50_ms: Option<f64>,
    ttft_p95_ms: Option<f64>,
    ttft_p99_ms: Option<f64>,
    total_avg_ms: Option<f64>,
    total_p50_ms: Option<f64>,
    total_p95_ms: Option<f64>,
    total_p99_ms: Option<f64>,
}

impl LatencyRow {
    fn into_latency(self) -> StatisticsLatency {
        StatisticsLatency {
            queue: StatisticsLatencyStats {
                avg_ms: self.queue_avg_ms,
                p50_ms: self.queue_p50_ms,
                p95_ms: self.queue_p95_ms,
                p99_ms: self.queue_p99_ms,
            },
            ttft: StatisticsLatencyStats {
                avg_ms: self.ttft_avg_ms,
                p50_ms: self.ttft_p50_ms,
                p95_ms: self.ttft_p95_ms,
                p99_ms: self.ttft_p99_ms,
            },
            total: StatisticsLatencyStats {
                avg_ms: self.total_avg_ms,
                p50_ms: self.total_p50_ms,
                p95_ms: self.total_p95_ms,
                p99_ms: self.total_p99_ms,
            },
        }
    }
}

/// Aggregate row shared by every statistics query.
#[derive(Debug, FromQueryResult)]
pub(super) struct MetricsRow {
    requests: i64,
    success_requests: i64,
    input_tokens: i64,
    cached_tokens: i64,
    output_tokens: i64,
    /// Output tokens and milliseconds of completed requests with a positive
    /// output duration, used for `output_tps`.
    timed_output_tokens: i64,
    timed_output_ms: i64,
    total_tokens: i64,
    cost: Decimal,
    #[sea_orm(nested(prefix = ""))]
    latency: LatencyRow,
}

impl MetricsRow {
    pub(super) fn into_metrics(self) -> StatisticsMetrics {
        StatisticsMetrics {
            requests: self.requests,
            success_rate: (self.requests > 0)
                .then(|| self.success_requests as f64 / self.requests as f64),
            input_tokens: self.input_tokens,
            cached_tokens: self.cached_tokens,
            output_tokens: self.output_tokens,
            output_tps: output_tps(self.timed_output_tokens, self.timed_output_ms),
            total_tokens: self.total_tokens,
            cost: Amount::from_decimal(self.cost),
            latency: self.latency.into_latency(),
        }
    }
}

/// Aggregate row grouped by upstream or virtual key.
#[derive(Debug, FromQueryResult)]
pub(super) struct GroupRow {
    id: Option<HyUuid>,
    name: Option<String>,
    #[sea_orm(nested(prefix = ""))]
    metrics: MetricsRow,
}

impl GroupRow {
    pub(super) fn into_parts(self) -> (Option<HyUuid>, Option<String>, StatisticsMetrics) {
        (self.id, self.name, self.metrics.into_metrics())
    }
}

/// One aggregate row of the series query.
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
        StatisticsMetrics,
    ) {
        (self.bucket, self.id, self.name, self.metrics.into_metrics())
    }
}

fn summary_query(from: DateTime<Utc>, to: DateTime<Utc>) -> Select<request_logs::Entity> {
    let query = request_logs::Entity::find()
        .select_only()
        .filter(completed_range(from, to));
    select_metrics(query)
}

pub(super) async fn summary<C>(db: &C, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<MetricsRow>
where
    C: ConnectionTrait,
{
    summary_query(from, to)
        .into_model::<MetricsRow>()
        .one(db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("statistics aggregate returned no row"))
}

/// `HAVING (MAX(<name_expr>) ILIKE ... OR <id>::text ILIKE ...)` for the group
/// search.
fn name_having(dim: GroupDimension, q: Option<&str>) -> Option<SimpleExpr> {
    let q = q?;
    ilike_query(q, |term| {
        ilike_expr(Expr::cust(dim.name_expr), term).or(ilike_id(&dim.id, term))
    })
}

/// Parse the `-`/`+`/comma sort grammar, accepting only names resolved by
/// `resolve`. Unknown fields are ignored.
pub(super) fn parse_sorts<T>(
    sort: Option<&str>,
    mut resolve: impl FnMut(&str) -> Option<T>,
) -> Vec<(T, Order)> {
    let Some(sort) = sort else {
        return Vec::new();
    };
    sort.split(',')
        .filter_map(|item| {
            let (name, order) = if let Some(name) = item.strip_prefix('-') {
                (name, Order::Desc)
            } else if let Some(name) = item.strip_prefix('+') {
                (name, Order::Asc)
            } else {
                (item, Order::Asc)
            };
            Some((resolve(name)?, order))
        })
        .collect()
}

/// Parse the `sort` parameter into whitelisted aggregate orderings. Unknown
/// fields are ignored; an empty result means no ordering at all.
fn group_sorts(sort: Option<&str>) -> Vec<(SimpleExpr, Order)> {
    parse_sorts(sort, |name| match name {
        "requests" => Some(Expr::cust(REQUESTS)),
        "total_tokens" => Some(Expr::cust(TOTAL_TOKENS)),
        "cost" => Some(Expr::cust(COST)),
        "output_tps" | "tps" => Some(output_tps_expr()),
        _ => None,
    })
}

fn apply_group_sort(
    mut query: Select<request_logs::Entity>,
    sort: Option<&str>,
    id_column: request_logs::Column,
) -> Select<request_logs::Entity> {
    let sorts = group_sorts(sort);
    let has_sort = !sorts.is_empty();
    for (expr, order) in sorts {
        query = query.order_by(expr, order);
    }
    if has_sort {
        // Keep pagination deterministic when the requested sort has ties.
        query = query.order_by_asc(id_column);
    }
    query
}

/// The two columns that distinguish an upstream group from a virtual-key group.
#[derive(Clone, Copy)]
pub(super) struct GroupDimension {
    id: request_logs::Column,
    name_expr: &'static str,
    /// Exclude rows without a group id (the unrouted upstream group).
    exclude_null: bool,
    /// Restrict groups to entities that are currently enabled.
    enabled_expr: &'static str,
}

impl GroupDimension {
    pub(super) const UPSTREAM: Self = Self {
        id: request_logs::Column::UpstreamLlmId,
        name_expr: "MAX(request_logs.upstream_llm_name)",
        exclude_null: true,
        enabled_expr: "request_logs.upstream_llm_id IN \
                       (SELECT id FROM upstream_llms WHERE enable = TRUE)",
    };

    pub(super) const VIRTUAL_KEY: Self = Self {
        id: request_logs::Column::VirtualKeyId,
        name_expr: "MAX(request_logs.virtual_key_name)",
        exclude_null: false,
        enabled_expr: "request_logs.virtual_key_id IN \
                       (SELECT id FROM virtual_keys WHERE enable = TRUE)",
    };
}

/// Filters and ordering shared by the grouped queries.
pub(super) struct GroupFilter<'a> {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub q: Option<&'a str>,
    pub sort: Option<&'a str>,
}

fn group_base(dim: GroupDimension, filter: &GroupFilter<'_>) -> Select<request_logs::Entity> {
    let mut query = request_logs::Entity::find()
        .select_only()
        .column_as(dim.id, "id")
        .column_as(Expr::cust(dim.name_expr), "name")
        .filter(completed_range(filter.from, filter.to))
        .filter(Expr::cust(dim.enabled_expr))
        .group_by(dim.id);
    if dim.exclude_null {
        query = query.filter(dim.id.is_not_null());
    }
    if let Some(having) = name_having(dim, filter.q) {
        query = query.having(having);
    }
    query
}

fn group_page_query(dim: GroupDimension, filter: &GroupFilter<'_>) -> Select<request_logs::Entity> {
    let query = apply_group_sort(group_base(dim, filter), filter.sort, dim.id);
    select_metrics(query)
}

pub(super) async fn groups<C>(
    db: &C,
    dim: GroupDimension,
    filter: &GroupFilter<'_>,
    page: &PaginationParam,
) -> Result<(Vec<GroupRow>, u64)>
where
    C: ConnectionTrait,
{
    let (total, rows) = actix_cloud::tokio::try_join!(
        group_base(dim, filter).count(db),
        group_page_query(dim, filter)
            .limit(page.size)
            .offset(page.left())
            .into_model::<GroupRow>()
            .all(db),
    )?;
    Ok((rows, total))
}

fn series_query(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    group_by: SeriesGroupBy,
    id: Option<HyUuid>,
) -> Select<request_logs::Entity> {
    // The origin is bound once in the select list; `GROUP BY "bucket"` uses
    // the output alias so PostgreSQL does not see a second bind parameter and
    // reject the expression as "not grouped".
    let bucket_expr = Expr::cust_with_values(
        format!(
            "date_bin('{}', request_logs.created_at, $1)",
            grain.sql_interval()
        ),
        [from],
    );
    let mut query = request_logs::Entity::find()
        .select_only()
        .column_as(bucket_expr, "bucket")
        .filter(completed_range(from, to));
    query = match group_by {
        SeriesGroupBy::Upstream => query.filter(Expr::cust(GroupDimension::UPSTREAM.enabled_expr)),
        SeriesGroupBy::VirtualKey => {
            query.filter(Expr::cust(GroupDimension::VIRTUAL_KEY.enabled_expr))
        }
        SeriesGroupBy::None => query,
    };
    query = match (group_by, id) {
        (SeriesGroupBy::Upstream, Some(id)) => {
            query.filter(request_logs::Column::UpstreamLlmId.eq(id))
        }
        (SeriesGroupBy::VirtualKey, Some(id)) => {
            query.filter(request_logs::Column::VirtualKeyId.eq(id))
        }
        _ => query,
    };
    let query = match group_by {
        SeriesGroupBy::None => query
            .column_as(Expr::cust("NULL::uuid"), "id")
            .column_as(Expr::cust("NULL::varchar"), "name")
            .group_by(Expr::cust("\"bucket\"")),
        SeriesGroupBy::Upstream => series_grouped(query, GroupDimension::UPSTREAM),
        SeriesGroupBy::VirtualKey => series_grouped(query, GroupDimension::VIRTUAL_KEY),
    };
    let query = select_metrics(query).order_by_asc(Expr::cust("\"bucket\""));
    match group_by {
        SeriesGroupBy::None => query,
        SeriesGroupBy::Upstream => query.order_by_asc(GroupDimension::UPSTREAM.id),
        SeriesGroupBy::VirtualKey => query.order_by_asc(GroupDimension::VIRTUAL_KEY.id),
    }
}

fn series_grouped(
    query: Select<request_logs::Entity>,
    dim: GroupDimension,
) -> Select<request_logs::Entity> {
    query
        .column_as(dim.id, "id")
        .column_as(Expr::cust(dim.name_expr), "name")
        .group_by(Expr::cust("\"bucket\""))
        .group_by(dim.id)
}

pub(super) async fn series<C>(
    db: &C,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    group_by: SeriesGroupBy,
    id: Option<HyUuid>,
) -> Result<Vec<SeriesRow>>
where
    C: ConnectionTrait,
{
    Ok(series_query(from, to, grain, group_by, id)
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
        prefix: &str,
        avg: Option<f64>,
        p50: Option<f64>,
        p95: Option<f64>,
        p99: Option<f64>,
    ) {
        row.insert(format!("{prefix}_avg_ms"), Value::Double(avg));
        row.insert(format!("{prefix}_p50_ms"), Value::Double(p50));
        row.insert(format!("{prefix}_p95_ms"), Value::Double(p95));
        row.insert(format!("{prefix}_p99_ms"), Value::Double(p99));
    }

    #[test]
    fn normal_summary_sql() {
        let (from, to) = window();
        let sql = summary_query(from, to).build(DbBackend::Postgres).sql;
        assert!(sql.contains("COUNT(*) AS \"requests\""));
        assert!(sql.contains("COUNT(*) FILTER (WHERE request_logs.status_code >= 200"));
        assert!(sql.contains("COALESCE(SUM(request_logs.total_tokens), 0)"));
        assert!(sql.contains("COALESCE(SUM(request_logs.cost), 0::numeric)"));
        assert!(sql.contains("AS \"timed_output_tokens\""));
        assert!(sql.contains("AS \"timed_output_ms\""));
        assert!(sql.contains("AVG(request_logs.queue_ms)::float8"));
        assert!(sql.contains("AVG(request_logs.ttft_ms)::float8"));
        assert!(sql.contains("AVG(request_logs.total_ms)::float8"));
        assert!(sql.contains("AS \"queue_p95_ms\""));
        assert!(sql.contains("AS \"ttft_p99_ms\""));
        assert!(sql.contains("AS \"total_p50_ms\""));
        assert!(sql.contains("percentile_cont(0.95::float8)"));
        assert!(sql.contains("\"request_logs\".\"created_at\" >= $"));
        assert!(sql.contains("\"request_logs\".\"created_at\" < $"));
    }

    #[test]
    fn normal_upstreams_sql_with_filter_and_page() {
        let (from, to) = window();
        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, Some("openai"), None),
        )
        .limit(10)
        .offset(20)
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("MAX(request_logs.upstream_llm_name)) ILIKE"),
            "{sql}"
        );
        assert_eq!(sql.matches("ILIKE").count(), 2, "{sql}");
        assert!(sql.contains("\"upstream_llm_id\""), "{sql}");
        assert!(
            sql.contains("\"request_logs\".\"upstream_llm_id\" IS NOT NULL"),
            "{sql}"
        );
        assert!(sql.contains("LIMIT $"), "{sql}");
        assert!(sql.contains("OFFSET $"), "{sql}");
        // No sort parameter means no aggregate ordering.
        assert!(!sql.contains("ORDER BY COALESCE"), "{sql}");
        assert!(
            !sql.contains("ORDER BY \"request_logs\".\"upstream_llm_id\""),
            "{sql}"
        );
    }

    #[test]
    fn normal_group_sort_sql() {
        let (from, to) = window();
        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, None, Some("-requests")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(sql.contains("ORDER BY COUNT(*) DESC"), "{sql}");
        assert!(
            sql.contains("\"request_logs\".\"upstream_llm_id\" ASC"),
            "{sql}"
        );

        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, None, Some("-total_tokens")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("ORDER BY COALESCE(SUM(request_logs.total_tokens), 0) DESC"),
            "{sql}"
        );
        assert!(
            sql.contains("\"request_logs\".\"upstream_llm_id\" ASC"),
            "{sql}"
        );

        let sql = group_page_query(
            GroupDimension::VIRTUAL_KEY,
            &filter(from, to, None, Some("cost,total_tokens")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("ORDER BY COALESCE(SUM(request_logs.cost), 0::numeric) ASC"),
            "{sql}"
        );
        assert!(
            sql.contains("COALESCE(SUM(request_logs.total_tokens), 0) ASC"),
            "{sql}"
        );
        assert!(
            sql.contains(
                "request_logs.virtual_key_id IN (SELECT id FROM virtual_keys WHERE enable = TRUE)"
            ),
            "{sql}"
        );

        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, None, Some("-output_tps")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("ORDER BY COALESCE((SUM(request_logs.output_tokens) FILTER"),
            "{sql}"
        );
        assert!(sql.contains("NULLIF(SUM(request_logs.output_ms"), "{sql}");
        assert!(sql.contains(" DESC"), "{sql}");

        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, None, Some("tps")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("ORDER BY COALESCE((SUM(request_logs.output_tokens) FILTER"),
            "{sql}"
        );
        assert!(sql.contains(" ASC"), "{sql}");

        let sql = group_page_query(
            GroupDimension::UPSTREAM,
            &filter(from, to, None, Some("unknown")),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(!sql.contains("ORDER BY COALESCE"), "{sql}");
        assert!(
            !sql.contains("ORDER BY \"request_logs\".\"upstream_llm_id\""),
            "{sql}"
        );
    }

    #[test]
    fn normal_upstreams_count_sql_skips_metrics() {
        let (from, to) = window();
        let sql = group_base(
            GroupDimension::UPSTREAM,
            &filter(from, to, Some("openai"), None),
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("GROUP BY \"request_logs\".\"upstream_llm_id\""),
            "{sql}"
        );
        assert!(
            sql.contains("MAX(request_logs.upstream_llm_name)) ILIKE"),
            "{sql}"
        );
        assert!(
            sql.contains("\"request_logs\".\"upstream_llm_id\" IS NOT NULL"),
            "{sql}"
        );
        assert!(
            sql.contains(
                "request_logs.upstream_llm_id IN (SELECT id FROM upstream_llms WHERE enable = TRUE)"
            ),
            "{sql}"
        );
        assert!(!sql.contains("percentile_cont"), "{sql}");
    }

    #[test]
    fn normal_series_sql_groups_by_bucket_alias() {
        let (from, to) = window();
        let id = HyUuid::new();
        let grain = EffectiveGrain {
            grain: crate::core::statistics::StatisticsGrain::Minute,
            factor: 1,
        };
        let sql = series_query(from, to, grain, SeriesGroupBy::Upstream, Some(id))
            .build(DbBackend::Postgres)
            .sql;
        assert!(
            sql.contains("date_bin('1 minute', request_logs.created_at, $1) AS \"bucket\""),
            "{sql}"
        );
        assert!(sql.contains("\"upstream_llm_id\" = $"), "{sql}");
        assert!(
            sql.contains(
                "request_logs.upstream_llm_id IN (SELECT id FROM upstream_llms WHERE enable = TRUE)"
            ),
            "{sql}"
        );
        assert!(
            sql.contains("GROUP BY \"bucket\", \"request_logs\".\"upstream_llm_id\""),
            "{sql}"
        );
        assert!(
            sql.contains("ORDER BY \"bucket\" ASC, \"request_logs\".\"upstream_llm_id\" ASC"),
            "{sql}"
        );

        let sql = series_query(from, to, grain, SeriesGroupBy::VirtualKey, Some(id))
            .build(DbBackend::Postgres)
            .sql;
        assert!(sql.contains("\"virtual_key_id\" = $"), "{sql}");
        assert!(
            sql.contains(
                "request_logs.virtual_key_id IN (SELECT id FROM virtual_keys WHERE enable = TRUE)"
            ),
            "{sql}"
        );

        let sql = series_query(
            from,
            to,
            EffectiveGrain {
                grain: crate::core::statistics::StatisticsGrain::Hour,
                factor: 2,
            },
            SeriesGroupBy::None,
            None,
        )
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains("date_bin('2 hours', request_logs.created_at, $1)"),
            "{sql}"
        );
        // The overall series includes disabled entities' historical logs.
        assert!(
            !sql.contains("IN (SELECT id FROM upstream_llms WHERE enable = TRUE)"),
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
            ("input_tokens".to_owned(), Value::BigInt(Some(100))),
            ("cached_tokens".to_owned(), Value::BigInt(Some(20))),
            ("output_tokens".to_owned(), Value::BigInt(Some(30))),
            ("timed_output_tokens".to_owned(), Value::BigInt(Some(30))),
            ("timed_output_ms".to_owned(), Value::BigInt(Some(3000))),
            ("total_tokens".to_owned(), Value::BigInt(Some(130))),
            (
                "cost".to_owned(),
                Value::Decimal(Some(Decimal::new(1234, 2))),
            ),
        ]);
        latency_values(
            &mut row,
            "queue",
            Some(1.0),
            Some(1.0),
            Some(2.0),
            Some(3.0),
        );
        latency_values(
            &mut row,
            "ttft",
            Some(10.0),
            Some(9.0),
            Some(20.0),
            Some(30.0),
        );
        latency_values(
            &mut row,
            "total",
            Some(12.5),
            Some(10.0),
            Some(40.0),
            Some(50.0),
        );
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row]])
            .into_connection();
        let metrics = summary(&db, from, to).await.unwrap().into_metrics();
        assert_eq!(metrics.requests, 10);
        assert_eq!(metrics.success_rate, Some(0.8));
        assert_eq!(metrics.input_tokens, 100);
        assert_eq!(metrics.cached_tokens, 20);
        assert_eq!(metrics.output_tokens, 30);
        assert_eq!(metrics.output_tps, Some(10.0));
        assert_eq!(metrics.total_tokens, 130);
        assert_eq!(metrics.cost.to_string(), "12.34");
        assert_eq!(metrics.latency.queue.avg_ms, Some(1.0));
        assert_eq!(metrics.latency.queue.p99_ms, Some(3.0));
        assert_eq!(metrics.latency.ttft.p95_ms, Some(20.0));
        assert_eq!(metrics.latency.total.avg_ms, Some(12.5));
        assert_eq!(metrics.latency.total.p50_ms, Some(10.0));
        assert_eq!(metrics.latency.total.p95_ms, Some(40.0));
        assert_eq!(metrics.latency.total.p99_ms, Some(50.0));
    }

    #[actix_cloud::tokio::test]
    async fn normal_group_decodes_nested_metrics() {
        let (from, to) = window();
        let expected_id = HyUuid::new();
        let mut row = BTreeMap::from([
            ("id".to_owned(), Value::Uuid(Some(expected_id.0))),
            (
                "name".to_owned(),
                Value::String(Some("openai-a".to_owned())),
            ),
            ("requests".to_owned(), Value::BigInt(Some(4))),
            ("success_requests".to_owned(), Value::BigInt(Some(3))),
            ("input_tokens".to_owned(), Value::BigInt(Some(10))),
            ("cached_tokens".to_owned(), Value::BigInt(Some(2))),
            ("output_tokens".to_owned(), Value::BigInt(Some(5))),
            ("timed_output_tokens".to_owned(), Value::BigInt(Some(5))),
            ("timed_output_ms".to_owned(), Value::BigInt(Some(2500))),
            ("total_tokens".to_owned(), Value::BigInt(Some(17))),
            (
                "cost".to_owned(),
                Value::Decimal(Some(Decimal::new(2500, 4))),
            ),
        ]);
        latency_values(
            &mut row,
            "queue",
            Some(2.0),
            Some(2.0),
            Some(3.0),
            Some(4.0),
        );
        latency_values(
            &mut row,
            "ttft",
            Some(20.0),
            Some(15.0),
            Some(30.0),
            Some(40.0),
        );
        latency_values(
            &mut row,
            "total",
            Some(25.0),
            Some(20.0),
            Some(35.0),
            Some(45.0),
        );
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row]])
            .into_connection();
        let rows = group_page_query(GroupDimension::UPSTREAM, &filter(from, to, None, None))
            .limit(10)
            .offset(0)
            .into_model::<GroupRow>()
            .all(&db)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let (id, name, metrics) = rows.into_iter().next().unwrap().into_parts();
        assert_eq!(id, Some(expected_id));
        assert_eq!(name.as_deref(), Some("openai-a"));
        assert_eq!(metrics.requests, 4);
        assert_eq!(metrics.success_rate, Some(0.75));
        assert_eq!(metrics.output_tps, Some(2.0));
        assert_eq!(metrics.total_tokens, 17);
        assert_eq!(metrics.cost.to_string(), "0.25");
        assert_eq!(metrics.latency.ttft.p50_ms, Some(15.0));
        assert_eq!(metrics.latency.total.p99_ms, Some(45.0));
    }
}
