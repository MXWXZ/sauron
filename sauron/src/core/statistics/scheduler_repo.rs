use std::collections::HashMap;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::{
    ActiveValue::Set,
    ConnectionTrait, DbBackend, FromQueryResult, QueryFilter, QuerySelect, Statement,
    prelude::*,
    sea_query::{Expr, ExprTrait, Value},
};

use crate::core::{
    entity::{scheduler_samples, upstream_llms},
    gateway::SchedulerLoad,
    ilike_id, ilike_query, ilike_term,
    statistics::EffectiveGrain,
};

/// Aggregate scheduler capacity and upstream counts.
#[derive(Debug, FromQueryResult)]
pub(super) struct TotalsRow {
    pub upstreams: i64,
    pub unlimited_upstreams: i64,
    pub total_concurrency: i64,
}

/// One upstream row of the live scheduler view.
#[derive(Debug, FromQueryResult)]
pub(crate) struct UpstreamRow {
    pub id: HyUuid,
    pub name: String,
    pub enable: bool,
    pub max_concurrency: i32,
}

/// One aggregate bucket of the scheduler series.
#[derive(Debug, FromQueryResult)]
pub(super) struct SeriesRow {
    pub bucket: DateTime<Utc>,
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    pub in_flight_avg: Option<f64>,
    pub in_flight_max: Option<i32>,
    pub queued_avg: Option<f64>,
    pub queued_max: Option<i32>,
    pub load_avg: Option<f64>,
    pub load_max: Option<f64>,
}

pub(super) async fn totals<C>(db: &C) -> Result<TotalsRow>
where
    C: ConnectionTrait,
{
    upstream_llms::Entity::find()
        .select_only()
        .column_as(Expr::cust("COUNT(*)"), "upstreams")
        .column_as(
            Expr::cust("COUNT(*) FILTER (WHERE upstream_llms.max_concurrency = 0)"),
            "unlimited_upstreams",
        )
        .column_as(
            Expr::cust("COALESCE(SUM(upstream_llms.max_concurrency), 0)"),
            "total_concurrency",
        )
        .into_model::<TotalsRow>()
        .one(db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("scheduler totals returned no row"))
}

/// List upstreams matching the `q` search; ordering and pagination happen in
/// memory because they depend on live scheduler state.
pub(crate) async fn upstreams<C>(db: &C, q: Option<&str>) -> Result<Vec<UpstreamRow>>
where
    C: ConnectionTrait,
{
    let mut query = upstream_llms::Entity::find()
        .select_only()
        .column(upstream_llms::Column::Id)
        .column(upstream_llms::Column::Name)
        .column(upstream_llms::Column::Enable)
        .column(upstream_llms::Column::MaxConcurrency);
    if let Some(cond) = q.and_then(|q| {
        ilike_query(q, |term| {
            ilike_term(&upstream_llms::Column::Name, term)
                .or(ilike_id(&upstream_llms::Column::Id, term))
        })
    }) {
        query = query.filter(cond);
    }
    Ok(query.into_model::<UpstreamRow>().all(db).await?)
}

/// Write one sample per upstream at `at`, ignoring rows already written for
/// the same upstream and minute by another instance.
pub(super) async fn sample<C>(
    db: &C,
    at: DateTime<Utc>,
    loads: &HashMap<HyUuid, SchedulerLoad>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let limits = concurrency_limits(db).await?;
    if limits.is_empty() {
        return Ok(());
    }
    let rows = limits
        .into_iter()
        .map(|(upstream_id, max_concurrency)| {
            let (in_flight, queued) = loads
                .get(&upstream_id)
                .map_or((0, 0), |load| (load.in_flight, load.queued));
            scheduler_samples::ActiveModel {
                id: Set(HyUuid::new()),
                upstream_llm_id: Set(upstream_id),
                in_flight: Set(in_flight),
                queued: Set(queued),
                concurrency: Set(max_concurrency),
                created_at: Set(at),
            }
        })
        .collect::<Vec<_>>();
    scheduler_samples::Entity::insert_many(rows)
        .on_conflict_do_nothing_on([
            scheduler_samples::Column::UpstreamLlmId,
            scheduler_samples::Column::CreatedAt,
        ])
        .exec(db)
        .await?;
    Ok(())
}

/// Concurrency limit of every configured upstream; `0` means unlimited.
pub(super) async fn concurrency_limits<C>(db: &C) -> Result<HashMap<HyUuid, i32>>
where
    C: ConnectionTrait,
{
    let rows = upstream_llms::Entity::find()
        .select_only()
        .column(upstream_llms::Column::Id)
        .column(upstream_llms::Column::MaxConcurrency)
        .into_model::<UpstreamSlot>()
        .all(db)
        .await?;
    Ok(rows
        .into_iter()
        .map(|upstream| (upstream.id, upstream.max_concurrency))
        .collect())
}

#[derive(Debug, FromQueryResult)]
struct UpstreamSlot {
    id: HyUuid,
    max_concurrency: i32,
}

pub(super) async fn series<C>(
    db: &C,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    id: Option<HyUuid>,
) -> Result<Vec<SeriesRow>>
where
    C: ConnectionTrait,
{
    let stmt = series_statement(from, to, grain, id);
    let rows = db.query_all_raw(stmt).await?;
    Ok(rows
        .into_iter()
        .map(|row| SeriesRow::from_query_result(&row, ""))
        .collect::<Result<Vec<_>, _>>()?)
}

/// Build the two-level aggregation query: sum the per-upstream samples of one
/// instant first, then average/max those totals within each bucket.
fn series_statement(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: EffectiveGrain,
    id: Option<HyUuid>,
) -> Statement {
    let interval = grain.sql_interval();
    let bucket = format!("date_bin('{interval}', sampled.created_at, $1) AS bucket");
    let metrics = "AVG(sampled.in_flight)::float8 AS in_flight_avg, \
                   MAX(sampled.in_flight)::int AS in_flight_max, \
                   AVG(sampled.queued)::float8 AS queued_avg, \
                   MAX(sampled.queued)::int AS queued_max";
    let grouped_load = "AVG(CASE WHEN sampled.concurrency > 0 \
                           THEN sampled.in_flight::float8 / sampled.concurrency ELSE 0 END)::float8 \
                           AS load_avg, \
                       MAX(CASE WHEN sampled.concurrency > 0 \
                           THEN sampled.in_flight::float8 / sampled.concurrency ELSE 0 END)::float8 \
                           AS load_max";
    let overall_load = "AVG(sampled.load)::float8 AS load_avg, \
                        MAX(sampled.load)::float8 AS load_max";
    let origin = Value::from(from);
    let (sql, values) = match id {
        Some(id) => (
            format!(
                "SELECT {bucket}, sampled.upstream_llm_id AS id, \
                 upstream_llms.name AS name, {metrics}, {grouped_load} \
                 FROM scheduler_samples AS sampled \
                 JOIN upstream_llms ON upstream_llms.id = sampled.upstream_llm_id \
                 WHERE sampled.created_at >= $2 AND sampled.created_at < $3 \
                 AND sampled.upstream_llm_id = $4 \
                 GROUP BY bucket, sampled.upstream_llm_id, upstream_llms.name \
                 ORDER BY bucket"
            ),
            vec![origin, Value::from(from), Value::from(to), Value::from(id)],
        ),
        None => (
            format!(
                "SELECT {bucket}, NULL::uuid AS id, NULL::varchar AS name, \
                 {metrics}, {overall_load} \
                 FROM ( \
                     SELECT created_at, SUM(in_flight) AS in_flight, SUM(queued) AS queued, \
                     CASE WHEN SUM(concurrency) > 0 \
                         THEN SUM(CASE WHEN concurrency > 0 THEN in_flight ELSE 0 END)::float8 \
                             / SUM(concurrency) ELSE 0 END AS load \
                     FROM scheduler_samples \
                     WHERE created_at >= $2 AND created_at < $3 \
                     GROUP BY created_at \
                 ) AS sampled \
                 GROUP BY bucket \
                 ORDER BY bucket"
            ),
            vec![origin, Value::from(from), Value::from(to)],
        ),
    };
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

#[cfg(test)]
mod tests {
    use actix_cloud::chrono::TimeZone;

    use super::*;

    fn grain() -> EffectiveGrain {
        EffectiveGrain {
            grain: crate::core::statistics::StatisticsGrain::Minute,
            factor: 1,
        }
    }

    #[test]
    fn series_sql_sums_upstreams_before_bucketing() {
        let from = Utc.with_ymd_and_hms(2026, 11, 26, 9, 0, 0).unwrap();
        let to = from + actix_cloud::chrono::Duration::hours(1);
        let stmt = series_statement(from, to, grain(), None);
        assert!(stmt.sql.contains("SUM(in_flight)"), "{}", stmt.sql);
        assert!(stmt.sql.contains("SUM(concurrency)"), "{}", stmt.sql);
        // The load numerator only counts slot-limited upstreams.
        assert!(
            stmt.sql
                .contains("SUM(CASE WHEN concurrency > 0 THEN in_flight ELSE 0 END)"),
            "{}",
            stmt.sql
        );
        assert!(stmt.sql.contains("AS load_avg"), "{}", stmt.sql);
        assert!(stmt.sql.contains("FROM scheduler_samples"), "{}", stmt.sql);
        assert!(stmt.sql.contains("GROUP BY created_at"), "{}", stmt.sql);
        assert!(stmt.sql.contains("date_bin('1 minute'"), "{}", stmt.sql);
        assert!(!stmt.sql.contains("upstream_llms"), "{}", stmt.sql);
    }

    #[test]
    fn grouped_series_sql_filters_the_upstream() {
        let from = Utc.with_ymd_and_hms(2026, 11, 26, 9, 0, 0).unwrap();
        let to = from + actix_cloud::chrono::Duration::hours(1);
        let id = HyUuid::new();
        let stmt = series_statement(from, to, grain(), Some(id));
        assert!(stmt.sql.contains("upstream_llms.name"), "{}", stmt.sql);
        assert!(stmt.sql.contains("sampled.concurrency"), "{}", stmt.sql);
        assert!(stmt.sql.contains("$4"), "{}", stmt.sql);
        assert!(!stmt.sql.contains("SUM(in_flight)"), "{}", stmt.sql);
    }
}
