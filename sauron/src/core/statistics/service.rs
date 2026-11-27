use actix_cloud::chrono::{DateTime, Duration, SubsecRound, Utc};
use actix_cloud_extra::{HyUuid, api::PaginationParam};
use sea_orm::ConnectionTrait;

use super::{
    mcp_repo,
    repo::{self, GroupDimension, GroupFilter},
};
use crate::core::{
    setting::{BILLING_CURRENCY, DEFAULT_BILLING_CURRENCY, service::SettingService},
    statistics::{
        EffectiveGrain, McpSeriesGroupBy, McpStatisticsGroupListRespData,
        McpStatisticsGroupRespData, McpStatisticsMetrics, McpStatisticsPointRespData,
        McpStatisticsSeriesQuery, McpStatisticsSeriesRespData, McpStatisticsSeriesRespItem,
        McpStatisticsSummaryRespData, SeriesGroupBy, StatisticsGrain, StatisticsGroupListRespData,
        StatisticsGroupQuery, StatisticsGroupRespData, StatisticsMetrics, StatisticsPointRespData,
        StatisticsQuery, StatisticsSeriesQuery, StatisticsSeriesRespData, StatisticsSeriesRespItem,
        StatisticsSummaryRespData,
    },
};

/// Maximum number of points returned by the series endpoint.
const MAX_POINTS: i64 = 1000;

#[derive(Debug, thiserror::Error)]
pub enum StatisticsServiceError {
    #[error("invalid statistics time range")]
    InvalidRange,
    #[error("group id is required for a grouped series")]
    SeriesIdRequired,
    #[error("tool name is required for a tool series")]
    SeriesToolRequired,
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
    ) -> ServiceResult<StatisticsSummaryRespData> {
        let (from, to) = resolve_range(query.from, query.to)?;
        let row = repo::summary(self.db, from, to).await?;
        Ok(StatisticsSummaryRespData {
            from,
            to,
            currency: self.currency().await?,
            metrics: row.into_metrics(),
        })
    }

    pub async fn upstreams(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        self.groups(GroupDimension::UPSTREAM, query, page).await
    }

    pub async fn virtual_keys(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        self.groups(GroupDimension::VIRTUAL_KEY, query, page).await
    }

    async fn groups(
        &self,
        dim: GroupDimension,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<StatisticsGroupListRespData> {
        let (from, to) = resolve_range(query.from, query.to)?;
        let filter = GroupFilter {
            from,
            to,
            q: query.q.as_deref(),
            sort: query.sort.as_deref(),
        };
        let (rows, total) = repo::groups(self.db, dim, &filter, &page).await?;
        Ok(StatisticsGroupListRespData {
            from,
            to,
            currency: self.currency().await?,
            total,
            items: group_items(rows),
        })
    }

    pub async fn series(
        &self,
        query: StatisticsSeriesQuery,
    ) -> ServiceResult<StatisticsSeriesRespData> {
        let id = series_group_id(query.group_by, query.id)?;
        let window = StatisticsWindow::resolve(query.from, query.to, query.grain)?;
        let buckets = window.buckets()?;
        let rows = repo::series(
            self.db,
            window.from,
            window.to,
            window.grain,
            query.group_by,
            id,
        )
        .await?;

        let rows: Vec<_> = rows.into_iter().map(|row| row.into_parts()).collect();
        let empty = rows.is_empty();
        let (id, name) = if query.group_by == SeriesGroupBy::None {
            (None, None)
        } else {
            rows.first()
                .map(|(_, id, name, _)| (*id, name.clone()))
                .unwrap_or((None, None))
        };
        let series = if query.group_by != SeriesGroupBy::None && empty {
            Vec::new()
        } else {
            let mut rows = rows
                .into_iter()
                .map(|(bucket, _, _, metrics)| (bucket, metrics));
            let points = fill_series_points(&buckets, &mut rows, zero_filled_metrics)
                .into_iter()
                .map(|(time, metrics)| StatisticsPointRespData { time, metrics })
                .collect();
            vec![StatisticsSeriesRespItem { id, name, points }]
        };

        Ok(StatisticsSeriesRespData {
            from: window.from,
            to: window.to,
            grain: window.grain.label(),
            currency: self.currency().await?,
            series,
        })
    }

    pub async fn mcps_summary(
        &self,
        query: StatisticsQuery,
    ) -> ServiceResult<McpStatisticsSummaryRespData> {
        let (from, to) = resolve_range(query.from, query.to)?;
        let row = mcp_repo::summary(self.db, from, to).await?;
        Ok(McpStatisticsSummaryRespData {
            from,
            to,
            metrics: row.into_metrics(),
        })
    }

    pub async fn mcps_upstreams(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<McpStatisticsGroupListRespData> {
        self.mcp_groups(mcp_repo::GroupKind::Upstream, query, page)
            .await
    }

    pub async fn mcps_virtual_keys(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<McpStatisticsGroupListRespData> {
        self.mcp_groups(mcp_repo::GroupKind::VirtualKey, query, page)
            .await
    }

    pub async fn mcps_tools(
        &self,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<McpStatisticsGroupListRespData> {
        self.mcp_groups(mcp_repo::GroupKind::Tool, query, page)
            .await
    }

    async fn mcp_groups(
        &self,
        kind: mcp_repo::GroupKind,
        query: StatisticsGroupQuery,
        page: PaginationParam,
    ) -> ServiceResult<McpStatisticsGroupListRespData> {
        let (from, to) = resolve_range(query.from, query.to)?;
        let filter = GroupFilter {
            from,
            to,
            q: query.q.as_deref(),
            sort: query.sort.as_deref(),
        };
        let (rows, total) = mcp_repo::groups(self.db, kind, &filter, &page).await?;
        Ok(McpStatisticsGroupListRespData {
            from,
            to,
            total,
            items: rows
                .into_iter()
                .map(|row| {
                    let (id, name, tool, metrics) = row.into_parts();
                    McpStatisticsGroupRespData {
                        id,
                        name,
                        tool,
                        metrics,
                    }
                })
                .collect(),
        })
    }

    pub async fn mcps_series(
        &self,
        query: McpStatisticsSeriesQuery,
    ) -> ServiceResult<McpStatisticsSeriesRespData> {
        let id = mcp_series_group_id(query.group_by, query.id)?;
        let tool = mcp_series_tool(query.group_by, query.tool)?;
        let window = StatisticsWindow::resolve(query.from, query.to, query.grain)?;
        let buckets = window.buckets()?;
        let rows = mcp_repo::series(
            self.db,
            window.from,
            window.to,
            window.grain,
            query.group_by,
            id,
            tool.as_deref(),
        )
        .await?;

        let rows: Vec<_> = rows.into_iter().map(|row| row.into_parts()).collect();
        let empty = rows.is_empty();
        let (id, name) = if query.group_by == McpSeriesGroupBy::None {
            (None, None)
        } else {
            rows.first()
                .map(|(_, id, name, _)| (*id, name.clone()))
                .unwrap_or((None, None))
        };
        let series = if query.group_by != McpSeriesGroupBy::None && empty {
            Vec::new()
        } else {
            let mut rows = rows
                .into_iter()
                .map(|(bucket, _, _, metrics)| (bucket, metrics));
            let points = fill_series_points(&buckets, &mut rows, zero_filled_mcp_metrics)
                .into_iter()
                .map(|(time, metrics)| McpStatisticsPointRespData { time, metrics })
                .collect();
            vec![McpStatisticsSeriesRespItem { id, name, points }]
        };

        Ok(McpStatisticsSeriesRespData {
            from: window.from,
            to: window.to,
            grain: window.grain.label(),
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

/// The series endpoint reports missing metrics as zero instead of null so
/// charts do not get gaps.
fn zero_filled_metrics(mut metrics: StatisticsMetrics) -> StatisticsMetrics {
    metrics.success_rate = Some(metrics.success_rate.unwrap_or(0.0));
    metrics.latency.queue.zero_fill();
    metrics.latency.ttft.zero_fill();
    metrics.latency.total.zero_fill();
    metrics
}

/// Zero-fill a missing MCP series point.
fn zero_filled_mcp_metrics(mut metrics: McpStatisticsMetrics) -> McpStatisticsMetrics {
    metrics.success_rate = Some(metrics.success_rate.unwrap_or(0.0));
    metrics.latency.zero_fill();
    metrics
}

/// Zero-fill the bucket timeline from the ordered aggregate rows.
fn fill_series_points<M: Default>(
    buckets: &[DateTime<Utc>],
    rows: &mut impl Iterator<Item = (DateTime<Utc>, M)>,
    zero_fill: impl Fn(M) -> M,
) -> Vec<(DateTime<Utc>, M)> {
    let mut points = Vec::with_capacity(buckets.len());
    let mut next = rows.next();
    for time in buckets {
        let metrics = if next.as_ref().is_some_and(|(bucket, _)| bucket == time) {
            let (_, metrics) = next.take().expect("checked above");
            next = rows.next();
            metrics
        } else {
            M::default()
        };
        points.push((*time, zero_fill(metrics)));
    }
    points
}

fn group_items(rows: Vec<repo::GroupRow>) -> Vec<StatisticsGroupRespData> {
    rows.into_iter()
        .map(|row| {
            let (id, name, metrics) = row.into_parts();
            StatisticsGroupRespData { id, name, metrics }
        })
        .collect()
}

/// Resolve the series group id: required for grouped series and ignored for
/// the overall series.
fn series_group_id(group_by: SeriesGroupBy, id: Option<HyUuid>) -> ServiceResult<Option<HyUuid>> {
    match (group_by, id) {
        (SeriesGroupBy::None, _) => Ok(None),
        (_, Some(id)) => Ok(Some(id)),
        (_, None) => Err(StatisticsServiceError::SeriesIdRequired),
    }
}

/// Resolve the MCP series group id.
fn mcp_series_group_id(
    group_by: McpSeriesGroupBy,
    id: Option<HyUuid>,
) -> ServiceResult<Option<HyUuid>> {
    match (group_by, id) {
        (McpSeriesGroupBy::None, _) => Ok(None),
        (_, Some(id)) => Ok(Some(id)),
        (_, None) => Err(StatisticsServiceError::SeriesIdRequired),
    }
}

/// Resolve the MCP series tool name, required only for tool groups.
fn mcp_series_tool(
    group_by: McpSeriesGroupBy,
    tool: Option<String>,
) -> ServiceResult<Option<String>> {
    match group_by {
        McpSeriesGroupBy::Tool => tool
            .filter(|tool| !tool.is_empty())
            .map(Some)
            .ok_or(StatisticsServiceError::SeriesToolRequired),
        _ => Ok(None),
    }
}

/// Resolved, validated window of a series request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StatisticsWindow {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub grain: EffectiveGrain,
}

impl StatisticsWindow {
    pub(crate) fn resolve(
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        grain: StatisticsGrain,
    ) -> ServiceResult<Self> {
        let (from, to) = resolve_range(from, to)?;
        let grain = effective_grain(from, to, grain)?;
        Ok(Self { from, to, grain })
    }

    fn bucket_count(&self) -> ServiceResult<usize> {
        let span = (self.to - self.from)
            .num_microseconds()
            .ok_or(StatisticsServiceError::InvalidRange)?;
        Ok(ceil_div(span, self.grain.micros()) as usize)
    }

    fn buckets(&self) -> ServiceResult<Vec<DateTime<Utc>>> {
        let count = self.bucket_count()?;
        let stride = self.grain.micros();
        (0..count)
            .map(|i| {
                let offset = stride
                    .checked_mul(i as i64)
                    .ok_or(StatisticsServiceError::InvalidRange)?;
                self.from
                    .checked_add_signed(Duration::microseconds(offset))
                    .ok_or(StatisticsServiceError::InvalidRange)
            })
            .collect()
    }
}

/// Validate and truncate explicit `from`/`to` bounds.
fn resolve_range(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> ServiceResult<(DateTime<Utc>, DateTime<Utc>)> {
    let from = truncate_micros(from);
    let to = truncate_micros(to);
    if from >= to {
        return Err(StatisticsServiceError::InvalidRange);
    }
    Ok((from, to))
}

/// Enlarge `grain` by the smallest integer factor that keeps the series within
/// `MAX_POINTS`; the effective grain can be larger than a day.
fn effective_grain(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    grain: StatisticsGrain,
) -> ServiceResult<EffectiveGrain> {
    let span = (to - from)
        .num_microseconds()
        .ok_or(StatisticsServiceError::InvalidRange)?;
    let base_points = ceil_div(span, grain.micros());
    let factor = ceil_div(base_points, MAX_POINTS);
    Ok(EffectiveGrain { grain, factor })
}

fn ceil_div(value: i64, divisor: i64) -> i64 {
    value / divisor + i64::from(value % divisor != 0)
}

/// PostgreSQL stores `timestamptz` at microsecond precision; truncate Rust
/// bounds so zero-filled bucket timestamps equal `date_bin` output.
fn truncate_micros(value: DateTime<Utc>) -> DateTime<Utc> {
    value.trunc_subsecs(6)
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
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        grain: StatisticsGrain,
    ) -> ServiceResult<StatisticsWindow> {
        StatisticsWindow::resolve(from, to, grain)
    }

    #[test]
    fn normal_explicit_window() {
        let from = utc(2026, 11, 25, 16, 0, 0);
        let to = utc(2026, 11, 26, 9, 0, 0);
        let window = resolve(from, to, StatisticsGrain::Minute).unwrap();
        assert_eq!(window.from, from);
        assert_eq!(window.to, to);
        // 17 hours of minute buckets is over the limit, so the grain doubles.
        assert_eq!(
            window.grain,
            EffectiveGrain {
                grain: StatisticsGrain::Minute,
                factor: 2,
            }
        );
        assert_eq!(window.bucket_count().unwrap(), 510);
    }

    #[test]
    fn normal_microseconds_are_truncated() {
        let from = utc(2026, 11, 25, 16, 0, 0) + Duration::nanoseconds(123_456_789);
        let to = utc(2026, 11, 26, 9, 0, 0) + Duration::nanoseconds(987_654_321);
        let window = resolve(from, to, StatisticsGrain::Hour).unwrap();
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
    fn abnormal_empty_window() {
        let at = utc(2026, 11, 26, 9, 0, 0);
        assert!(matches!(
            resolve(at, at, StatisticsGrain::Minute),
            Err(StatisticsServiceError::InvalidRange)
        ));
        assert!(matches!(
            resolve(at, at - Duration::seconds(1), StatisticsGrain::Minute),
            Err(StatisticsServiceError::InvalidRange)
        ));
    }

    #[test]
    fn normal_effective_grain_grows_to_the_point_limit() {
        let from = utc(2026, 11, 26, 0, 0, 0);

        let window = resolve(
            from,
            from + Duration::minutes(1000),
            StatisticsGrain::Minute,
        )
        .unwrap();
        assert_eq!(
            window.grain,
            EffectiveGrain {
                grain: StatisticsGrain::Minute,
                factor: 1,
            }
        );
        assert_eq!(window.bucket_count().unwrap(), 1000);

        let window = resolve(
            from,
            from + Duration::minutes(1001),
            StatisticsGrain::Minute,
        )
        .unwrap();
        assert_eq!(
            window.grain,
            EffectiveGrain {
                grain: StatisticsGrain::Minute,
                factor: 2,
            }
        );
        assert_eq!(window.bucket_count().unwrap(), 501);

        let window = resolve(from, from + Duration::days(2000), StatisticsGrain::Day).unwrap();
        assert_eq!(
            window.grain,
            EffectiveGrain {
                grain: StatisticsGrain::Day,
                factor: 2,
            }
        );
        assert_eq!(window.bucket_count().unwrap(), 1000);
    }

    #[test]
    fn normal_buckets_cover_partial_windows() {
        let from = utc(2026, 11, 26, 9, 0, 0);
        let window = resolve(from, from + Duration::seconds(1), StatisticsGrain::Minute).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 1);

        let window = resolve(from, from + Duration::minutes(1), StatisticsGrain::Minute).unwrap();
        assert_eq!(window.bucket_count().unwrap(), 1);

        let window = resolve(
            from,
            from + Duration::minutes(2) + Duration::milliseconds(1),
            StatisticsGrain::Minute,
        )
        .unwrap();
        assert_eq!(window.bucket_count().unwrap(), 3);
        assert_eq!(
            window.buckets().unwrap().last().copied(),
            Some(from + Duration::minutes(2))
        );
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

    #[test]
    fn normal_mcp_series_metrics_use_zero_for_missing_values() {
        let metrics = zero_filled_mcp_metrics(McpStatisticsMetrics::default());
        assert_eq!(metrics.success_rate, Some(0.0));
        assert_eq!(metrics.latency.avg_ms, Some(0.0));
        assert_eq!(metrics.latency.p99_ms, Some(0.0));

        let point = McpStatisticsPointRespData {
            time: utc(2026, 11, 26, 9, 0, 0),
            metrics,
        };
        let json = serde_json::to_value(&point).unwrap();
        assert_eq!(json["success_rate"], 0.0);
        assert_eq!(json["latency"]["avg_ms"], 0.0);
        assert_eq!(json["latency"]["p99_ms"], 0.0);
    }

    #[test]
    fn normal_series_group_id_validation() {
        let id = HyUuid::new();
        assert_eq!(series_group_id(SeriesGroupBy::None, None).unwrap(), None);
        assert_eq!(
            series_group_id(SeriesGroupBy::None, Some(id)).unwrap(),
            None
        );
        assert_eq!(
            series_group_id(SeriesGroupBy::Upstream, Some(id)).unwrap(),
            Some(id)
        );
        for group_by in [SeriesGroupBy::Upstream, SeriesGroupBy::VirtualKey] {
            assert!(matches!(
                series_group_id(group_by, None),
                Err(StatisticsServiceError::SeriesIdRequired)
            ));
        }
    }

    #[test]
    fn normal_mcp_series_validation() {
        let id = HyUuid::new();
        assert_eq!(
            mcp_series_group_id(McpSeriesGroupBy::None, None).unwrap(),
            None
        );
        assert_eq!(
            mcp_series_group_id(McpSeriesGroupBy::Upstream, Some(id)).unwrap(),
            Some(id)
        );
        for group_by in [
            McpSeriesGroupBy::Upstream,
            McpSeriesGroupBy::VirtualKey,
            McpSeriesGroupBy::Tool,
        ] {
            assert!(matches!(
                mcp_series_group_id(group_by, None),
                Err(StatisticsServiceError::SeriesIdRequired)
            ));
        }

        let tool = "read_file".to_owned();
        assert_eq!(
            mcp_series_tool(McpSeriesGroupBy::Tool, Some(tool.clone())).unwrap(),
            Some(tool)
        );
        assert!(matches!(
            mcp_series_tool(McpSeriesGroupBy::Tool, None),
            Err(StatisticsServiceError::SeriesToolRequired)
        ));
        assert_eq!(
            mcp_series_tool(McpSeriesGroupBy::Upstream, Some("ignored".to_owned())).unwrap(),
            None
        );
    }
}
