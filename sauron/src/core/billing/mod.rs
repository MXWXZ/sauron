//! Cost calculation, quota periods and durable usage accounting.

use std::collections::HashMap;

use actix_cloud::chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use sea_orm::{ActiveValue::Set, ConnectionTrait, prelude::Decimal};

use crate::core::entity::{
    billing::{
        Amount, ClockTime, DailyQuota, MonthlyQuota, PeriodUsage, Pricing, Quota, QuotaUsage,
        VirtualKeyQuota,
    },
    upstream_llms::{self, Provider},
    usage_counters, virtual_keys,
};

mod repo;

use repo::{PERIOD_DAILY, PERIOD_MONTHLY, SCOPE_UPSTREAM, SCOPE_VIRTUAL_KEY};

/// Default daily reset time used for usage tracking when no quota is set.
const DEFAULT_DAILY_RESET: ClockTime = ClockTime(0);
/// Default monthly reset day used for usage tracking when no quota is set.
const DEFAULT_MONTHLY_RESET_DAY: u8 = 1;

/// One quota period with its configured limit.
#[derive(Clone, Copy, Debug)]
struct PeriodSpec {
    period: &'static str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    limit: Option<Amount>,
}

/// An active quota violation and the earliest time it could clear.
#[derive(Clone, Copy, Debug)]
pub struct OverQuota {
    pub reset_at: DateTime<Utc>,
}

fn time_parts(reset: ClockTime) -> (u32, u32) {
    let minutes = u32::from(reset.minutes());
    debug_assert!(minutes < 1440);
    (minutes / 60, minutes % 60)
}

fn utc_at(date: NaiveDate, reset: ClockTime) -> DateTime<Utc> {
    let (hour, minute) = time_parts(reset);
    Utc.from_utc_datetime(
        &date
            .and_hms_opt(hour, minute, 0)
            .expect("clock time is within one day"),
    )
}

/// Resolve a daily/monthly boundary; `24:00` means the end of `date`.
fn reset_at(date: NaiveDate, reset: ClockTime) -> DateTime<Utc> {
    if reset.minutes() == 1440 {
        utc_at(date + Duration::days(1), ClockTime(0))
    } else {
        utc_at(date, reset)
    }
}

fn previous_month(year: i32, month: u32) -> (i32, u32) {
    if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn last_day(year: i32, month: u32) -> u32 {
    let (year, month) = next_month(year, month);
    NaiveDate::from_ymd_opt(year, month, 1)
        .expect("month start is valid")
        .pred_opt()
        .expect("month start has a previous day")
        .day()
}

fn month_reset(year: i32, month: u32, reset_day: u8, reset: ClockTime) -> DateTime<Utc> {
    let day = u32::from(reset_day.clamp(1, 31)).min(last_day(year, month));
    reset_at(
        NaiveDate::from_ymd_opt(year, month, day).expect("clamped day is valid"),
        reset,
    )
}

/// Current daily period of `now`.
pub fn daily_period(now: DateTime<Utc>, reset: ClockTime) -> (DateTime<Utc>, DateTime<Utc>) {
    let today = now.date_naive();
    let today_reset = reset_at(today, reset);
    if now < today_reset {
        (today_reset - Duration::days(1), today_reset)
    } else {
        (today_reset, today_reset + Duration::days(1))
    }
}

/// Current monthly period of `now`.
pub fn monthly_period(
    now: DateTime<Utc>,
    reset_day: u8,
    reset: ClockTime,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let this_reset = month_reset(now.year(), now.month(), reset_day, reset);
    if now < this_reset {
        let (year, month) = previous_month(now.year(), now.month());
        (month_reset(year, month, reset_day, reset), this_reset)
    } else {
        let (year, month) = next_month(now.year(), now.month());
        (this_reset, month_reset(year, month, reset_day, reset))
    }
}

fn daily_spec(daily: Option<&DailyQuota>, now: DateTime<Utc>) -> PeriodSpec {
    let reset = daily.map_or(DEFAULT_DAILY_RESET, |quota| quota.reset);
    let (start, end) = daily_period(now, reset);
    PeriodSpec {
        period: PERIOD_DAILY,
        start,
        end,
        limit: daily.map(|quota| quota.limit),
    }
}

fn monthly_spec(monthly: Option<&MonthlyQuota>, now: DateTime<Utc>) -> PeriodSpec {
    let reset_day = monthly.map_or(DEFAULT_MONTHLY_RESET_DAY, |quota| quota.reset_day);
    let reset = monthly.map_or(DEFAULT_DAILY_RESET, |quota| quota.reset);
    let (start, end) = monthly_period(now, reset_day, reset);
    PeriodSpec {
        period: PERIOD_MONTHLY,
        start,
        end,
        limit: monthly.map(|quota| quota.limit),
    }
}

/// Daily/monthly limits shared by upstream and virtual-key quota types.
trait QuotaLimits {
    fn daily(&self) -> Option<&DailyQuota>;
    fn monthly(&self) -> Option<&MonthlyQuota>;
}

impl QuotaLimits for Quota {
    fn daily(&self) -> Option<&DailyQuota> {
        self.daily.as_ref()
    }

    fn monthly(&self) -> Option<&MonthlyQuota> {
        self.monthly.as_ref()
    }
}

impl QuotaLimits for VirtualKeyQuota {
    fn daily(&self) -> Option<&DailyQuota> {
        self.daily.as_ref()
    }

    fn monthly(&self) -> Option<&MonthlyQuota> {
        self.monthly.as_ref()
    }
}

fn quota_periods<Q>(quota: &Q, now: DateTime<Utc>) -> [PeriodSpec; 2]
where
    Q: QuotaLimits + ?Sized,
{
    [
        daily_spec(quota.daily(), now),
        monthly_spec(quota.monthly(), now),
    ]
}

/// Load the usage of both periods, defaulting missing rows to zero.
async fn load_usage<C>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    specs: &[PeriodSpec; 2],
) -> Result<(Decimal, Decimal)>
where
    C: ConnectionTrait,
{
    let (daily, monthly) =
        repo::find_amounts(db, scope, scope_id, specs[0].start, specs[1].start).await?;
    Ok((
        daily.unwrap_or(Decimal::ZERO),
        monthly.unwrap_or(Decimal::ZERO),
    ))
}

fn period_usage(spec: PeriodSpec, used: Decimal) -> PeriodUsage {
    let used = Amount::from_decimal(used.max(Decimal::ZERO));
    PeriodUsage {
        used,
        limit: spec.limit,
        remaining: spec.limit.map(|limit| {
            Amount::from_decimal((limit.decimal() - used.decimal()).max(Decimal::ZERO))
        }),
        reset_at: spec.end,
    }
}

fn build_quota_usage(specs: &[PeriodSpec; 2], daily: Decimal, monthly: Decimal) -> QuotaUsage {
    QuotaUsage {
        daily: period_usage(specs[0], daily),
        monthly: period_usage(specs[1], monthly),
    }
}

async fn quota_usage_for<C, Q>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    quota: &Q,
    now: DateTime<Utc>,
) -> Result<QuotaUsage>
where
    C: ConnectionTrait,
    Q: QuotaLimits + ?Sized,
{
    let specs = quota_periods(quota, now);
    let (daily, monthly) = load_usage(db, scope, scope_id, &specs).await?;
    Ok(build_quota_usage(&specs, daily, monthly))
}

/// Current usage of `upstream`.
pub async fn upstream_quota_usage<C>(
    db: &C,
    upstream: &upstream_llms::Model,
    now: DateTime<Utc>,
) -> Result<QuotaUsage>
where
    C: ConnectionTrait,
{
    quota_usage_for(db, SCOPE_UPSTREAM, upstream.id, &upstream.quota, now).await
}

/// Current usage of virtual key `vkey_id`.
pub async fn virtual_key_quota_usage<C>(
    db: &C,
    vkey_id: HyUuid,
    quota: &VirtualKeyQuota,
    now: DateTime<Utc>,
) -> Result<QuotaUsage>
where
    C: ConnectionTrait,
{
    quota_usage_for(db, SCOPE_VIRTUAL_KEY, vkey_id, quota, now).await
}

/// Current usage of a page of upstreams, loaded in one query.
pub async fn upstream_quota_usage_many<C>(
    db: &C,
    upstreams: &[upstream_llms::Model],
    now: DateTime<Utc>,
) -> Result<Vec<QuotaUsage>>
where
    C: ConnectionTrait,
{
    let items: Vec<_> = upstreams
        .iter()
        .map(|upstream| (upstream.id, quota_periods(&upstream.quota, now)))
        .collect();
    let amounts = load_usage_many(db, SCOPE_UPSTREAM, &items).await?;
    Ok(items
        .iter()
        .map(|(id, specs)| {
            let (daily, monthly) = amounts
                .get(id)
                .copied()
                .unwrap_or((Decimal::ZERO, Decimal::ZERO));
            build_quota_usage(specs, daily, monthly)
        })
        .collect())
}

/// Current usage of a page of virtual keys, loaded in one query.
pub async fn virtual_key_quota_usage_many<C>(
    db: &C,
    vkeys: &[virtual_keys::Model],
    now: DateTime<Utc>,
) -> Result<Vec<QuotaUsage>>
where
    C: ConnectionTrait,
{
    let items: Vec<_> = vkeys
        .iter()
        .map(|vkey| (vkey.id, quota_periods(&vkey.quota, now)))
        .collect();
    let amounts = load_usage_many(db, SCOPE_VIRTUAL_KEY, &items).await?;
    Ok(items
        .iter()
        .map(|(id, specs)| {
            let (daily, monthly) = amounts
                .get(id)
                .copied()
                .unwrap_or((Decimal::ZERO, Decimal::ZERO));
            build_quota_usage(specs, daily, monthly)
        })
        .collect())
}

async fn load_usage_many<C>(
    db: &C,
    scope: &str,
    items: &[(HyUuid, [PeriodSpec; 2])],
) -> Result<HashMap<HyUuid, (Decimal, Decimal)>>
where
    C: ConnectionTrait,
{
    if items.is_empty() {
        return Ok(HashMap::new());
    }
    let keys: Vec<_> = items
        .iter()
        .flat_map(|(id, specs)| specs.iter().map(|spec| (*id, spec.period, spec.start)))
        .collect();
    let rows = repo::find_amounts_many(db, scope, &keys).await?;
    let mut amounts: HashMap<HyUuid, (Decimal, Decimal)> = HashMap::new();
    for row in rows {
        let entry = amounts
            .entry(row.scope_id)
            .or_insert((Decimal::ZERO, Decimal::ZERO));
        match row.period.as_str() {
            PERIOD_DAILY => entry.0 = row.amount,
            PERIOD_MONTHLY => entry.1 = row.amount,
            _ => {}
        }
    }
    Ok(amounts)
}

/// Usage of a newly created upstream, before it has any requests.
pub fn upstream_empty_quota_usage(quota: &Quota, now: DateTime<Utc>) -> QuotaUsage {
    let specs = quota_periods(quota, now);
    build_quota_usage(&specs, Decimal::ZERO, Decimal::ZERO)
}

/// Usage of a newly created virtual key, before it has any requests.
pub fn virtual_key_empty_quota_usage(quota: &VirtualKeyQuota, now: DateTime<Utc>) -> QuotaUsage {
    let specs = quota_periods(quota, now);
    build_quota_usage(&specs, Decimal::ZERO, Decimal::ZERO)
}

async fn check_over_quota<C, Q>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    quota: &Q,
    now: DateTime<Utc>,
) -> Result<Option<OverQuota>>
where
    C: ConnectionTrait,
    Q: QuotaLimits + ?Sized,
{
    let specs = quota_periods(quota, now);
    if specs.iter().all(|spec| spec.limit.is_none()) {
        return Ok(None);
    }
    let (daily, monthly) = load_usage(db, scope, scope_id, &specs).await?;
    let used = [daily, monthly];
    let mut reset_at: Option<DateTime<Utc>> = None;
    for (spec, used) in specs.iter().zip(used) {
        if let Some(limit) = spec.limit
            && used >= limit.decimal()
        {
            reset_at = Some(reset_at.map_or(spec.end, |current| current.min(spec.end)));
        }
    }
    Ok(reset_at.map(|reset_at| OverQuota { reset_at }))
}

/// Whether `upstream` has exhausted a configured quota.
pub async fn upstream_over_quota<C>(
    db: &C,
    upstream: &upstream_llms::Model,
    now: DateTime<Utc>,
) -> Result<Option<OverQuota>>
where
    C: ConnectionTrait,
{
    check_over_quota(db, SCOPE_UPSTREAM, upstream.id, &upstream.quota, now).await
}

/// Whether virtual key `vkey_id` has exhausted a configured quota.
pub async fn virtual_key_over_quota<C>(
    db: &C,
    vkey_id: HyUuid,
    quota: &VirtualKeyQuota,
    now: DateTime<Utc>,
) -> Result<Option<OverQuota>>
where
    C: ConnectionTrait,
{
    check_over_quota(db, SCOPE_VIRTUAL_KEY, vkey_id, quota, now).await
}

fn usage_row(
    scope: &'static str,
    scope_id: HyUuid,
    spec: PeriodSpec,
    amount: Decimal,
) -> usage_counters::ActiveModel {
    usage_counters::ActiveModel {
        scope: Set(scope.to_owned()),
        scope_id: Set(scope_id),
        period: Set(spec.period.to_owned()),
        period_start: Set(spec.start),
        amount: Set(amount),
        ..Default::default()
    }
}

/// Record `cost` for one completed upstream attempt in the current periods of
/// both the upstream and the virtual key.
pub async fn record_usage<C>(
    db: &C,
    vkey_id: HyUuid,
    vkey_quota: &VirtualKeyQuota,
    upstream_id: HyUuid,
    upstream_quota: &Quota,
    cost: Decimal,
    at: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    if cost <= Decimal::ZERO {
        return Ok(());
    }
    let upstream_specs = quota_periods(upstream_quota, at);
    let vkey_specs = quota_periods(vkey_quota, at);
    let mut rows = Vec::with_capacity(4);
    for spec in upstream_specs {
        rows.push(usage_row(SCOPE_UPSTREAM, upstream_id, spec, cost));
    }
    for spec in vkey_specs {
        rows.push(usage_row(SCOPE_VIRTUAL_KEY, vkey_id, spec, cost));
    }
    repo::increment(db, rows).await
}

async fn backfill<C, Q>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    quota: &Q,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
    Q: QuotaLimits + ?Sized,
{
    let (upstream_id, vkey_id) = if scope == SCOPE_UPSTREAM {
        (Some(scope_id), None)
    } else {
        (None, Some(scope_id))
    };
    for spec in quota_periods(quota, now) {
        if spec.limit.is_none() {
            continue;
        }
        let total = repo::sum_request_cost(db, upstream_id, vkey_id, spec.start, spec.end).await?;
        repo::set_amount(db, scope, scope_id, spec.period, spec.start, total).await?;
    }
    Ok(())
}

/// Rebuild the current period amounts of an upstream from request logs.
pub async fn backfill_upstream<C>(
    db: &C,
    upstream: &upstream_llms::Model,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    backfill(db, SCOPE_UPSTREAM, upstream.id, &upstream.quota, now).await
}

/// Rebuild the current period amounts of a virtual key from request logs.
pub async fn backfill_virtual_key<C>(
    db: &C,
    vkey_id: HyUuid,
    quota: &VirtualKeyQuota,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    backfill(db, SCOPE_VIRTUAL_KEY, vkey_id, quota, now).await
}

/// Reset the current daily and monthly usage of a scope to zero.
async fn reset_current_usage<C, Q>(
    db: &C,
    scope: &str,
    scope_id: HyUuid,
    quota: &Q,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
    Q: QuotaLimits + ?Sized,
{
    for spec in quota_periods(quota, now) {
        repo::set_amount(db, scope, scope_id, spec.period, spec.start, Decimal::ZERO).await?;
    }
    Ok(())
}

/// Reset the current daily and monthly usage of `upstream`.
pub async fn reset_upstream_usage<C>(
    db: &C,
    upstream: &upstream_llms::Model,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    reset_current_usage(db, SCOPE_UPSTREAM, upstream.id, &upstream.quota, now).await
}

/// Reset the current daily and monthly usage of virtual key `vkey_id`.
pub async fn reset_virtual_key_usage<C>(
    db: &C,
    vkey_id: HyUuid,
    quota: &VirtualKeyQuota,
    now: DateTime<Utc>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    reset_current_usage(db, SCOPE_VIRTUAL_KEY, vkey_id, quota, now).await
}

/// Delete the usage rows of upstream `id`.
pub async fn delete_upstream_usage<C>(db: &C, id: HyUuid) -> Result<()>
where
    C: ConnectionTrait,
{
    repo::delete_scope(db, SCOPE_UPSTREAM, id).await
}

/// Delete the usage rows of virtual key `id`.
pub async fn delete_virtual_key_usage<C>(db: &C, id: HyUuid) -> Result<()>
where
    C: ConnectionTrait,
{
    repo::delete_scope(db, SCOPE_VIRTUAL_KEY, id).await
}

/// Delete the usage rows of upstreams `ids`.
pub async fn delete_upstream_usage_many<C>(db: &C, ids: &[HyUuid]) -> Result<()>
where
    C: ConnectionTrait,
{
    repo::delete_scope_many(db, SCOPE_UPSTREAM, ids).await
}

/// Delete the usage rows of virtual keys `ids`.
pub async fn delete_virtual_key_usage_many<C>(db: &C, ids: &[HyUuid]) -> Result<()>
where
    C: ConnectionTrait,
{
    repo::delete_scope_many(db, SCOPE_VIRTUAL_KEY, ids).await
}

/// Cost of one attempt in the global currency.
///
/// `None` means the response carried no usage information. A model without a
/// price is billed as zero.
pub fn cost(
    provider: Provider,
    pricing: &Pricing,
    model: &str,
    at: DateTime<Utc>,
    input_tokens: Option<i32>,
    cached_tokens: Option<i32>,
    output_tokens: Option<i32>,
) -> Option<Decimal> {
    if input_tokens.is_none() && cached_tokens.is_none() && output_tokens.is_none() {
        return None;
    }
    let Some(price) = pricing.effective(model, at) else {
        return Some(Decimal::ZERO);
    };
    let mut input = i64::from(input_tokens.unwrap_or(0).max(0));
    let cached = i64::from(cached_tokens.unwrap_or(0).max(0));
    let output = i64::from(output_tokens.unwrap_or(0).max(0));
    if provider == Provider::OpenAI {
        // OpenAI prompt tokens include cache hits.
        input = input.saturating_sub(cached);
    }
    let total = Decimal::from(input) * price.input.decimal()
        + Decimal::from(cached) * price.cached_input.decimal()
        + Decimal::from(output) * price.output.decimal();
    Some((total / Decimal::from(1_000_000)).trunc_with_scale(9))
}

#[cfg(test)]
mod tests {
    use actix_cloud::tokio;

    use super::*;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn daily_period_respects_reset_time() {
        let reset = ClockTime::parse("04:00").unwrap();
        let (start, end) = daily_period(at("2026-11-26T03:59:00Z"), reset);
        assert_eq!(start, at("2026-11-25T04:00:00Z"));
        assert_eq!(end, at("2026-11-26T04:00:00Z"));

        let (start, end) = daily_period(at("2026-11-26T04:00:00Z"), reset);
        assert_eq!(start, at("2026-11-26T04:00:00Z"));
        assert_eq!(end, at("2026-11-27T04:00:00Z"));
    }

    #[test]
    fn daily_period_accepts_end_of_day_reset() {
        let reset = ClockTime::parse("24:00").unwrap();
        let (start, end) = daily_period(at("2026-11-26T12:00:00Z"), reset);
        assert_eq!(start, at("2026-11-26T00:00:00Z"));
        assert_eq!(end, at("2026-11-27T00:00:00Z"));
    }

    #[test]
    fn monthly_period_accepts_end_of_day_reset() {
        let reset = ClockTime::parse("24:00").unwrap();
        let (start, end) = monthly_period(at("2026-11-01T12:00:00Z"), 1, reset);
        assert_eq!(start, at("2026-10-02T00:00:00Z"));
        assert_eq!(end, at("2026-11-02T00:00:00Z"));
    }

    #[actix_cloud::tokio::test]
    async fn reset_current_usage_upserts_both_periods() {
        use sea_orm::{DbBackend, MockDatabase};

        use crate::core::entity::usage_counters;

        let now = at("2026-11-26T12:00:00Z");
        let scope_id = HyUuid::new();
        let model = |period: &str| usage_counters::Model {
            id: HyUuid::new(),
            scope: SCOPE_UPSTREAM.to_owned(),
            scope_id,
            period: period.to_owned(),
            period_start: now,
            amount: Decimal::from(1),
            created_at: now,
            updated_at: now,
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([[model(PERIOD_DAILY)], [model(PERIOD_MONTHLY)]])
            .into_connection();

        reset_current_usage(&db, SCOPE_UPSTREAM, scope_id, &Quota::default(), now)
            .await
            .unwrap();

        let log = db.into_transaction_log();
        assert_eq!(log.len(), 2);
        for statement in &log {
            let sql = &statement.statements()[0].sql;
            assert!(sql.contains("ON CONFLICT"), "{sql}");
        }
    }

    #[test]
    fn monthly_period_clamps_short_months() {
        let reset = ClockTime::parse("00:00").unwrap();
        let (start, end) = monthly_period(at("2026-02-28T12:00:00Z"), 31, reset);
        assert_eq!(start, at("2026-02-28T00:00:00Z"));
        assert_eq!(end, at("2026-03-31T00:00:00Z"));

        let (start, end) = monthly_period(at("2026-02-27T12:00:00Z"), 31, reset);
        assert_eq!(start, at("2026-01-31T00:00:00Z"));
        assert_eq!(end, at("2026-02-28T00:00:00Z"));
    }

    #[test]
    fn leap_year_is_handled() {
        let reset = ClockTime::parse("00:00").unwrap();
        let (start, end) = monthly_period(at("2028-02-29T12:00:00Z"), 31, reset);
        assert_eq!(start, at("2028-02-29T00:00:00Z"));
        assert_eq!(end, at("2028-03-31T00:00:00Z"));

        let (start, end) = monthly_period(at("2028-02-28T12:00:00Z"), 31, reset);
        assert_eq!(start, at("2028-01-31T00:00:00Z"));
        assert_eq!(end, at("2028-02-29T00:00:00Z"));
    }

    #[test]
    fn cost_normalizes_provider_usage() {
        use std::collections::BTreeMap;

        use crate::core::entity::billing::{ModelPricing, PricePeriod};

        let pricing = Pricing {
            models: BTreeMap::from([(
                "m".to_owned(),
                ModelPricing {
                    input: Amount::parse("2").unwrap(),
                    output: Amount::parse("10").unwrap(),
                    cached_input: Some(Amount::parse("1").unwrap()),
                    periods: Vec::<PricePeriod>::new(),
                },
            )]),
        };
        let now = at("2026-11-26T12:00:00Z");
        // 1M uncached input, 0.5M cached input, 0.5M output.
        let anthropic = cost(
            Provider::Anthropic,
            &pricing,
            "m",
            now,
            Some(1_000_000),
            Some(500_000),
            Some(500_000),
        )
        .unwrap();
        assert_eq!(anthropic, Amount::parse("7.5").unwrap().decimal());

        let openai = cost(
            Provider::OpenAI,
            &pricing,
            "m",
            now,
            Some(1_500_000),
            Some(500_000),
            Some(500_000),
        )
        .unwrap();
        assert_eq!(openai, Amount::parse("7.5").unwrap().decimal());
    }

    #[test]
    fn missing_usage_and_pricing() {
        let pricing = Pricing::default();
        let now = at("2026-11-26T12:00:00Z");
        assert_eq!(
            cost(Provider::OpenAI, &pricing, "m", now, None, None, None),
            None
        );
        assert_eq!(
            cost(Provider::OpenAI, &pricing, "m", now, Some(1), None, None),
            Some(Amount::ZERO.decimal())
        );
    }
}
