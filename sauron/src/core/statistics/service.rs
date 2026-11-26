use std::collections::HashMap;

use actix_cloud::chrono::{DateTime, Datelike, Duration, NaiveDate, SubsecRound, TimeZone, Utc};
use actix_cloud_extra::{HyUuid, api::PaginationParam};
use sea_orm::{ConnectionTrait, prelude::Decimal};

use super::repo::{self, GroupDimension, GroupFilter};
use crate::core::{
    setting::{BILLING_CURRENCY, DEFAULT_BILLING_CURRENCY, service::SettingService},
    statistics::{
        SeriesGroupBy, StatisticsBucket, StatisticsGroupListRespData, StatisticsGroupQuery,
        StatisticsGroupRespData, StatisticsMetrics, StatisticsPointRespData, StatisticsQuery,
        StatisticsRange, StatisticsSeriesQuery, StatisticsSeriesRespData, StatisticsSeriesRespItem,
        StatisticsSummaryRespData,
    },
};

/// Maximum number of buckets requested by the series endpoint.
const MAX_BUCKETS: i64 = 1000;
/// Maximum number of `buckets × groups` points returned by the series endpoint.
const MAX_POINTS: i64 = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum StatisticsServiceError {
    #[error("invalid statistics time range")]
    InvalidRange,
    #[error("statistics range produces too many data points")]
    TooManyPoints,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

type ServiceResult<T> = Result<T, StatisticsServiceError>;

pub struct StatisticsService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> StatisticsService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    pub async fn summary(
        &self,
        query: StatisticsQuery,
        now: DateTime<Utc>,
    ) -> ServiceResult<StatisticsSummaryRespData> {
        let window = StatisticsWindow::resolve(query.range, query.from, query.to, now)?;
        let row = repo::summary(self.db, window.from, window.to).await?;
        Ok(StatisticsSummaryRespData {
            from: window.from,
            to: window.to,
            currency: self.currency().await?,
            metrics: row.into_metrics(),
        })
    }

    pub async fn upstreams(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
        now: DateTime<Utc>,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        self.groups(GroupDimension::UPSTREAM, query, page, now)
            .await
    }

    pub async fn virtual_keys(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
        now: DateTime<Utc>,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        self.groups(GroupDimension::VIRTUAL_KEY, query, page, now)
            .await
    }

    async fn groups(
        &self,
        dim: GroupDimension,
        query: StatisticsGroupQuery,
        page: PaginationParam,
        now: DateTime<Utc>,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        let window = StatisticsWindow::resolve(query.range, query.from, query.to, now)?;
        let filter = GroupFilter {
            from: window.from,
            to: window.to,
            q: query.q.as_deref(),
            sort: query.sort.as_deref(),
        };
        let (rows, total) = repo::groups(self.db, dim, &filter, &page).await?;
        Ok(StatisticsGroupListRespData {
            from: window.from,
            to: window.to,
            currency: self.currency().await?,
            total,
            items: group_items(rows),
        })
    }

    pub async fn series(
        &self,
        query: StatisticsSeriesQuery,
        now: DateTime<Utc>,
    ) -> ServiceResult<StatisticsSeriesRespData> {
        let window = StatisticsWindow::resolve(query.range, query.from, query.to, now)?;
        let buckets = window.buckets()?;
        let rows = repo::series(
            self.db,
            window.from,
            window.to,
            window.bucket,
            query.group_by,
        )
        .await?;

        let mut groups: HashMap<Option<HyUuid>, SeriesGroup> = HashMap::new();
        for row in rows {
            let (bucket, id, name, metrics) = row.into_parts();
            let group = groups.entry(id).or_insert_with(|| SeriesGroup {
                name,
                ..Default::default()
            });
            group.requests += metrics.requests;
            group.cost += metrics.cost.decimal();
            group.points.insert(bucket, metrics);
        }

        // The ungrouped series always exists, even when the window is empty.
        if query.group_by == SeriesGroupBy::None {
            groups.entry(None).or_default();
        }

        let mut order: Vec<(Option<HyUuid>, i64, Decimal)> = groups
            .iter()
            .map(|(id, group)| (*id, group.requests, group.cost))
            .collect();
        if (buckets.len() as i64) * (order.len() as i64) > MAX_POINTS {
            return Err(StatisticsServiceError::TooManyPoints);
        }
        order.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| cmp_group_id(a.0, b.0))
        });

        let series = order
            .into_iter()
            .map(|(id, _, _)| {
                let mut group = groups.remove(&id).expect("series id came from groups");
                let points = buckets
                    .iter()
                    .map(|time| StatisticsPointRespData {
                        time: *time,
                        metrics: zero_filled_metrics(group.points.remove(time).unwrap_or_default()),
                    })
                    .collect();
                StatisticsSeriesRespItem {
                    id,
                    name: group.name,
                    points,
                }
            })
            .collect();

        Ok(StatisticsSeriesRespData {
            from: window.from,
            to: window.to,
            range: query.range,
            bucket: window.bucket,
            currency: self.currency().await?,
            series,
        })
    }

    async fn currency(&self) -> ServiceResult<String> {
        let currency = SettingService::new(self.db)
            .get(&BILLING_CURRENCY)
            .await
            .map_err(|err| StatisticsServiceError::Other(anyhow::Error::new(err)))?;
        Ok(if currency.is_empty() {
            DEFAULT_BILLING_CURRENCY.to_owned()
        } else {
            currency
        })
    }
}

/// Accumulated per-group series data, filled while walking the aggregate rows.
#[derive(Default)]
struct SeriesGroup {
    name: Option<String>,
    requests: i64,
    cost: Decimal,
    points: HashMap<DateTime<Utc>, StatisticsMetrics>,
}

/// The series endpoint reports missing metrics as zero instead of null so
/// charts do not get gaps.
fn zero_filled_metrics(mut metrics: StatisticsMetrics) -> StatisticsMetrics {
    metrics.success_rate = Some(metrics.success_rate.unwrap_or(0.0));
    for stats in [
        &mut metrics.latency.queue,
        &mut metrics.latency.ttft,
        &mut metrics.latency.total,
    ] {
        stats.avg_ms = Some(stats.avg_ms.unwrap_or(0.0));
        stats.p50_ms = Some(stats.p50_ms.unwrap_or(0.0));
        stats.p95_ms = Some(stats.p95_ms.unwrap_or(0.0));
        stats.p99_ms = Some(stats.p99_ms.unwrap_or(0.0));
    }
    metrics
}

fn group_items(rows: Vec<repo::GroupRow>) -> Vec<StatisticsGroupRespData> {
    rows.into_iter()
        .map(|row| {
            let (id, name, metrics) = row.into_parts();
            StatisticsGroupRespData { id, name, metrics }
        })
        .collect()
}

/// `None` (unrouted upstream) sorts after every real id.
fn cmp_group_id(a: Option<HyUuid>, b: Option<HyUuid>) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(a), Some(b)) => a.0.cmp(&b.0),
    }
}

/// Resolved, validated window of a statistics request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StatisticsWindow {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub bucket: StatisticsBucket,
}

impl StatisticsWindow {
    pub(crate) fn resolve(
        range: StatisticsRange,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> ServiceResult<Self> {
        let now = truncate_micros(now);
        let (from, to) = match (from, to) {
            (Some(from), Some(to)) => (truncate_micros(from), truncate_micros(to)),
            (None, None) => fallback_window(range, now),
            _ => return Err(StatisticsServiceError::InvalidRange),
        };
        if from >= to {
            return Err(StatisticsServiceError::InvalidRange);
        }
        Ok(Self {
            from,
            to,
            bucket: range.bucket(),
        })
    }

    fn bucket_count(&self) -> ServiceResult<usize> {
        let span = (self.to - self.from)
            .num_microseconds()
            .ok_or(StatisticsServiceError::InvalidRange)?;
        let stride = self.bucket.micros();
        let count = span / stride;
        let count = if span % stride == 0 { count } else { count + 1 };
        if count > MAX_BUCKETS {
            return Err(StatisticsServiceError::TooManyPoints);
        }
        Ok(count as usize)
    }

    fn buckets(&self) -> ServiceResult<Vec<DateTime<Utc>>> {
        let count = self.bucket_count()?;
        let stride = self.bucket.micros();
        (0..count)
            .map(|i| {
                self.from
                    .checked_add_signed(Duration::microseconds(stride * i as i64))
                    .ok_or(StatisticsServiceError::InvalidRange)
            })
            .collect()
    }
}

/// PostgreSQL stores `timestamptz` at microsecond precision; truncate Rust
/// bounds so zero-filled bucket timestamps equal `date_bin` output.
fn truncate_micros(value: DateTime<Utc>) -> DateTime<Utc> {
    value.trunc_subsecs(6)
}

/// UTC fallback window used when the frontend omits `from`/`to`.
fn fallback_window(range: StatisticsRange, now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    let midnight = Utc.from_utc_datetime(
        &now.date_naive()
            .and_hms_opt(0, 0, 0)
            .expect("midnight is valid"),
    );
    match range {
        StatisticsRange::H1 => (now - Duration::hours(1), now),
        StatisticsRange::H12 => (now - Duration::hours(12), now),
        StatisticsRange::Today => (midnight, now),
        StatisticsRange::Week => (
            midnight - Duration::days(i64::from(now.weekday().num_days_from_monday())),
            now,
        ),
        StatisticsRange::Month => (
            Utc.from_utc_datetime(
                &NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
                    .expect("first day of month is valid")
                    .and_hms_opt(0, 0, 0)
                    .expect("midnight is valid"),
            ),
            now,
        ),
    }
}

#[cfg(test)]
mod tests {
    use actix_cloud::chrono::TimeZone;

    use super::*;

    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
            .unwrap()
    }

    fn resolve(
        range: StatisticsRange,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> ServiceResult<StatisticsWindow> {
        StatisticsWindow::resolve(range, from, to, utc(2026, 11, 26, 9, 30, 0))
    }

    #[test]
    fn normal_explicit_window() {
        let from = utc(2026, 11, 25, 16, 0, 0);
        let to = utc(2026, 11, 26, 9, 0, 0);
        let window = resolve(StatisticsRange::Week, Some(from), Some(to)).unwrap();
        assert_eq!(window.from, from);
        assert_eq!(window.to, to);
        assert_eq!(window.bucket, StatisticsBucket::H12);
    }

    #[test]
    fn normal_microseconds_are_truncated() {
        let from = utc(2026, 11, 25, 16, 0, 0) + Duration::nanoseconds(123_456_789);
        let to = utc(2026, 11, 26, 9, 0, 0) + Duration::nanoseconds(987_654_321);
        let window = resolve(StatisticsRange::H1, Some(from), Some(to)).unwrap();
        assert_eq!(
            window.from,
            utc(2026, 11, 25, 16, 0, 0) + Duration::microseconds(123_456)
        );
        assert_eq!(
            window.to,
            utc(2026, 11, 26, 9, 0, 0) + Duration::microseconds(987_654)
        );
    }

    #[test]
    fn abnormal_partial_bounds() {
        let from = utc(2026, 11, 25, 16, 0, 0);
        assert!(matches!(
            resolve(StatisticsRange::H1, Some(from), None),
            Err(StatisticsServiceError::InvalidRange)
        ));
        assert!(matches!(
            resolve(StatisticsRange::H1, None, Some(from)),
            Err(StatisticsServiceError::InvalidRange)
        ));
    }

    #[test]
    fn abnormal_empty_window() {
        let at = utc(2026, 11, 26, 9, 0, 0);
        assert!(matches!(
            resolve(StatisticsRange::H1, Some(at), Some(at)),
            Err(StatisticsServiceError::InvalidRange)
        ));
        assert!(matches!(
            resolve(
                StatisticsRange::H1,
                Some(at),
                Some(at - Duration::seconds(1))
            ),
            Err(StatisticsServiceError::InvalidRange)
        ));
    }

    #[test]
    fn boundary_fallback_windows() {
        let now = utc(2026, 11, 26, 9, 30, 0);
        let (from, to) = fallback_window(StatisticsRange::H1, now);
        assert_eq!(from, now - Duration::hours(1));
        assert_eq!(to, now);

        let (from, _) = fallback_window(StatisticsRange::Today, now);
        assert_eq!(from, utc(2026, 11, 26, 0, 0, 0));

        // 2026-11-26 is a Thursday; the ISO week starts on Monday the 23rd.
        let (from, _) = fallback_window(StatisticsRange::Week, now);
        assert_eq!(from, utc(2026, 11, 23, 0, 0, 0));

        let (from, _) = fallback_window(StatisticsRange::Month, now);
        assert_eq!(from, utc(2026, 11, 1, 0, 0, 0));
    }

    #[test]
    fn normal_bucket_counts() {
        let window = resolve(StatisticsRange::H1, None, None).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 60);

        let window = resolve(StatisticsRange::H12, None, None).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 24);

        let window = resolve(StatisticsRange::Today, None, None).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 10);

        let window = resolve(StatisticsRange::Week, None, None).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 7);

        let window = resolve(StatisticsRange::Month, None, None).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 26);
        assert_eq!(
            window.buckets().unwrap().last().copied(),
            Some(utc(2026, 11, 26, 0, 0, 0))
        );
    }

    #[test]
    fn boundary_bucket_count_with_partial_bucket() {
        let from = utc(2026, 11, 26, 9, 0, 0);
        let to = from + Duration::seconds(1);
        let window = resolve(StatisticsRange::H1, Some(from), Some(to)).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 1);

        let to = from + Duration::minutes(1);
        let window = resolve(StatisticsRange::H1, Some(from), Some(to)).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 1);

        let to = from + Duration::minutes(2) + Duration::milliseconds(1);
        let window = resolve(StatisticsRange::H1, Some(from), Some(to)).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 3);
    }

    #[test]
    fn abnormal_too_many_buckets() {
        let from = utc(2026, 11, 1, 0, 0, 0);
        let to = from + Duration::hours(17);
        let window = resolve(StatisticsRange::H1, Some(from), Some(to)).unwrap();
        assert!(matches!(
            window.bucket_count(),
            Err(StatisticsServiceError::TooManyPoints)
        ));
    }

    #[test]
    fn normal_series_metrics_use_zero_for_missing_values() {
        let metrics = zero_filled_metrics(StatisticsMetrics::default());
        assert_eq!(metrics.success_rate, Some(0.0));
        assert_eq!(metrics.latency.queue.avg_ms, Some(0.0));
        assert_eq!(metrics.latency.ttft.p95_ms, Some(0.0));
        assert_eq!(metrics.latency.total.p99_ms, Some(0.0));

        let point = StatisticsPointRespData {
            time: utc(2026, 11, 26, 9, 0, 0),
            metrics,
        };
        let json = serde_json::to_value(&point).unwrap();
        assert_eq!(json["success_rate"], 0.0);
        assert_eq!(json["latency"]["queue"]["avg_ms"], 0.0);
        assert_eq!(json["latency"]["ttft"]["p50_ms"], 0.0);
        assert_eq!(json["latency"]["total"]["p99_ms"], 0.0);
    }
}
