use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::{
    ActiveModelBehavior,
    ActiveValue::Set,
    ColumnTrait, Condition, QueryFilter, QuerySelect,
    prelude::*,
    sea_query::{Expr, ExprTrait, OnConflict},
};

use crate::core::entity::{request_logs, usage_counters};

/// Scope value of an upstream usage row.
pub(super) const SCOPE_UPSTREAM: &str = "upstream";
/// Scope value of a virtual key usage row.
pub(super) const SCOPE_VIRTUAL_KEY: &str = "virtual_key";
/// Period value of a daily usage row.
pub(super) const PERIOD_DAILY: &str = "daily";
/// Period value of a monthly usage row.
pub(super) const PERIOD_MONTHLY: &str = "monthly";

fn usage_conflict() -> OnConflict {
    OnConflict::columns([
        usage_counters::Column::Scope,
        usage_counters::Column::ScopeId,
        usage_counters::Column::Period,
        usage_counters::Column::PeriodStart,
    ])
    .to_owned()
}

/// Load the daily and monthly amounts of `scope_id` for the given period
/// starts. Missing rows are returned as `None`.
pub(super) async fn find_amounts<C>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    daily_start: DateTime<Utc>,
    monthly_start: DateTime<Utc>,
) -> Result<(Option<Decimal>, Option<Decimal>)>
where
    C: ConnectionTrait,
{
    let rows = usage_counters::Entity::find()
        .filter(usage_counters::Column::Scope.eq(scope))
        .filter(usage_counters::Column::ScopeId.eq(scope_id))
        .filter(
            Condition::any()
                .add(
                    usage_counters::Column::Period
                        .eq(PERIOD_DAILY)
                        .and(usage_counters::Column::PeriodStart.eq(daily_start)),
                )
                .add(
                    usage_counters::Column::Period
                        .eq(PERIOD_MONTHLY)
                        .and(usage_counters::Column::PeriodStart.eq(monthly_start)),
                ),
        )
        .all(db)
        .await?;
    let mut daily = None;
    let mut monthly = None;
    for row in rows {
        match row.period.as_str() {
            PERIOD_DAILY => daily = Some(row.amount),
            PERIOD_MONTHLY => monthly = Some(row.amount),
            _ => {}
        }
    }
    Ok((daily, monthly))
}

/// Load the usage rows matching the given `(scope_id, period, period_start)`
/// keys of `scope`.
pub(super) async fn find_amounts_many<C>(
    db: &C,
    scope: &str,
    keys: &[(HyUuid, &str, DateTime<Utc>)],
) -> Result<Vec<usage_counters::Model>>
where
    C: ConnectionTrait,
{
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut condition = Condition::any();
    for (scope_id, period, period_start) in keys.iter().copied() {
        condition = condition.add(
            usage_counters::Column::ScopeId
                .eq(scope_id)
                .and(usage_counters::Column::Period.eq(period))
                .and(usage_counters::Column::PeriodStart.eq(period_start)),
        );
    }
    usage_counters::Entity::find()
        .filter(usage_counters::Column::Scope.eq(scope))
        .filter(condition)
        .all(db)
        .await
        .map_err(Into::into)
}

/// Add `amount` to every matching usage row, inserting missing rows.
pub(super) async fn increment<C>(db: &C, rows: Vec<usage_counters::ActiveModel>) -> Result<()>
where
    C: ConnectionTrait,
{
    if rows.is_empty() {
        return Ok(());
    }
    let mut prepared = Vec::with_capacity(rows.len());
    for row in rows {
        prepared.push(row.before_save(db, true).await?);
    }
    usage_counters::Entity::insert_many(prepared)
        .on_conflict(
            usage_conflict()
                .value(
                    usage_counters::Column::Amount,
                    // Qualify the target column: an unqualified `amount` is
                    // ambiguous with `excluded.amount` in the upsert.
                    Expr::cust("usage_counters.amount").add(Expr::cust("excluded.amount")),
                )
                .value(
                    usage_counters::Column::UpdatedAt,
                    Expr::cust("excluded.updated_at"),
                )
                .to_owned(),
        )
        .exec(db)
        .await?;
    Ok(())
}

/// Set the amount of one usage row, inserting it when missing.
pub(super) async fn set_amount<C>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    period: &str,
    period_start: DateTime<Utc>,
    amount: Decimal,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let row = usage_counters::ActiveModel {
        scope: Set(scope.to_owned()),
        scope_id: Set(scope_id),
        period: Set(period.to_owned()),
        period_start: Set(period_start),
        amount: Set(amount),
        ..Default::default()
    }
    .before_save(db, true)
    .await?;
    usage_counters::Entity::insert(row)
        .on_conflict(
            usage_conflict()
                .value(usage_counters::Column::Amount, Expr::val(amount))
                .value(
                    usage_counters::Column::UpdatedAt,
                    Expr::cust("excluded.updated_at"),
                )
                .to_owned(),
        )
        .exec(db)
        .await?;
    Ok(())
}

/// Sum the recorded request cost of one upstream or virtual key in
/// `[start, end)`.
pub(super) async fn sum_request_cost<C>(
    db: &C,
    upstream_id: Option<HyUuid>,
    vkey_id: Option<HyUuid>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Decimal>
where
    C: ConnectionTrait,
{
    let mut query = request_logs::Entity::find()
        .select_only()
        .column_as(
            Expr::cust("COALESCE(SUM(request_logs.cost), 0::numeric)"),
            "total_cost",
        )
        .filter(request_logs::Column::CreatedAt.gte(start))
        .filter(request_logs::Column::CreatedAt.lt(end))
        .filter(request_logs::Column::Cost.is_not_null());
    if let Some(upstream_id) = upstream_id {
        query = query.filter(request_logs::Column::UpstreamLlmId.eq(upstream_id));
    }
    if let Some(vkey_id) = vkey_id {
        query = query.filter(request_logs::Column::VirtualKeyId.eq(vkey_id));
    }
    let total = query.into_tuple::<Decimal>().one(db).await?;
    Ok(total.unwrap_or(Decimal::ZERO))
}

/// Delete every usage row of one scope.
pub(super) async fn delete_scope<C>(db: &C, scope: &str, scope_id: HyUuid) -> Result<()>
where
    C: ConnectionTrait,
{
    delete_scope_many(db, scope, &[scope_id]).await
}

/// Delete every usage row of `ids` in one scope.
pub(super) async fn delete_scope_many<C>(db: &C, scope: &str, ids: &[HyUuid]) -> Result<()>
where
    C: ConnectionTrait,
{
    if ids.is_empty() {
        return Ok(());
    }
    usage_counters::Entity::delete_many()
        .filter(usage_counters::Column::Scope.eq(scope))
        .filter(usage_counters::Column::ScopeId.is_in(ids.iter().copied()))
        .exec(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use actix_cloud::tokio;
    use sea_orm::{DbBackend, MockDatabase};

    use super::*;

    fn model(
        scope: &str,
        scope_id: HyUuid,
        period: &str,
        amount: Decimal,
    ) -> usage_counters::Model {
        let now = Utc::now();
        usage_counters::Model {
            id: HyUuid::new(),
            scope: scope.to_owned(),
            scope_id,
            period: period.to_owned(),
            period_start: now,
            amount,
            created_at: now,
            updated_at: now,
        }
    }

    #[actix_cloud::tokio::test]
    async fn increment_upserts_additively() {
        let scope_id = HyUuid::new();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(
                SCOPE_UPSTREAM,
                scope_id,
                PERIOD_DAILY,
                Decimal::from(5),
            )]])
            .into_connection();
        let row = usage_counters::ActiveModel {
            scope: Set(SCOPE_UPSTREAM.to_owned()),
            scope_id: Set(scope_id),
            period: Set(PERIOD_DAILY.to_owned()),
            period_start: Set(Utc::now()),
            amount: Set(Decimal::from(5)),
            ..Default::default()
        };
        increment(&db, vec![row]).await.unwrap();
        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains("ON CONFLICT"), "{sql}");
        assert!(sql.contains("usage_counters.amount"), "{sql}");
        assert!(sql.contains("excluded.amount"), "{sql}");
        assert!(!sql.contains(r#""amount" = "amount""#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn set_amount_upserts_the_value() {
        let scope_id = HyUuid::new();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(
                SCOPE_VIRTUAL_KEY,
                scope_id,
                PERIOD_MONTHLY,
                Decimal::from(7),
            )]])
            .into_connection();
        set_amount(
            &db,
            SCOPE_VIRTUAL_KEY,
            scope_id,
            PERIOD_MONTHLY,
            Utc::now(),
            Decimal::from(7),
        )
        .await
        .unwrap();
        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains("ON CONFLICT"), "{sql}");
        assert!(sql.contains("excluded.updated_at"), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn find_amounts_many_loads_matching_rows() {
        let scope_id = HyUuid::new();
        let start = Utc::now();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![model(
                SCOPE_UPSTREAM,
                scope_id,
                PERIOD_DAILY,
                Decimal::from(3),
            )]])
            .into_connection();
        let rows = find_amounts_many(&db, SCOPE_UPSTREAM, &[(scope_id, PERIOD_DAILY, start)])
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].amount, Decimal::from(3));
        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains(r#""scope" = "#), "{sql}");
        assert!(sql.contains(r#""period_start" = "#), "{sql}");
    }

    #[actix_cloud::tokio::test]
    async fn sum_request_cost_returns_numeric() {
        use std::collections::BTreeMap;

        use sea_orm::{IntoMockRow, Value};

        let row = BTreeMap::from([(
            "total_cost".to_owned(),
            Value::Decimal(Some(Decimal::from(9))),
        )])
        .into_mock_row();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([[row]])
            .into_connection();
        let start = Utc::now();
        let total = sum_request_cost(&db, Some(HyUuid::new()), None, start, start)
            .await
            .unwrap();
        assert_eq!(total, Decimal::from(9));
        let log = db.into_transaction_log();
        let sql = &log[0].statements()[0].sql;
        assert!(sql.contains("SUM(request_logs.cost)"), "{sql}");
        assert!(!sql.contains("::bigint"), "{sql}");
    }
}
