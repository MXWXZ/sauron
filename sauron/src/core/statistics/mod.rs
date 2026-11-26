pub mod api;
mod repo;
pub mod service;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::billing::Amount;

/// Time range preset accepted by every statistics endpoint.
///
/// The frontend normally sends explicit `from`/`to` bounds computed in the
/// browser timezone; `range` selects the series bucket size and provides a UTC
/// fallback window when neither bound is given.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum StatisticsRange {
    #[default]
    #[serde(rename = "1h")]
    H1,
    #[serde(rename = "12h")]
    H12,
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "week")]
    Week,
    #[serde(rename = "month")]
    Month,
}

impl StatisticsRange {
    /// Bucket size used by the series endpoint for this range.
    pub const fn bucket(self) -> StatisticsBucket {
        match self {
            Self::H1 => StatisticsBucket::M1,
            Self::H12 => StatisticsBucket::M30,
            Self::Today => StatisticsBucket::H1,
            Self::Week => StatisticsBucket::H12,
            Self::Month => StatisticsBucket::D1,
        }
    }
}

/// Series bucket size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum StatisticsBucket {
    #[serde(rename = "1m")]
    M1,
    #[serde(rename = "30m")]
    M30,
    #[serde(rename = "1h")]
    H1,
    #[serde(rename = "12h")]
    H12,
    #[serde(rename = "1d")]
    D1,
}

impl StatisticsBucket {
    /// PostgreSQL interval literal used by `date_bin`.
    pub const fn sql_interval(self) -> &'static str {
        match self {
            Self::M1 => "1 minute",
            Self::M30 => "30 minutes",
            Self::H1 => "1 hour",
            Self::H12 => "12 hours",
            Self::D1 => "1 day",
        }
    }

    /// Bucket length in microseconds.
    pub const fn micros(self) -> i64 {
        match self {
            Self::M1 => 60 * 1_000_000,
            Self::M30 => 30 * 60 * 1_000_000,
            Self::H1 => 60 * 60 * 1_000_000,
            Self::H12 => 12 * 60 * 60 * 1_000_000,
            Self::D1 => 24 * 60 * 60 * 1_000_000,
        }
    }
}

/// Dimension of the series endpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum SeriesGroupBy {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "upstream")]
    Upstream,
    #[serde(rename = "virtual_key")]
    VirtualKey,
}

/// Query accepted by the summary, upstreams and virtual-keys endpoints.
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(default)]
pub struct StatisticsQuery {
    pub range: StatisticsRange,
    /// Inclusive lower bound; must be sent together with `to`.
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound; must be sent together with `from`.
    pub to: Option<DateTime<Utc>>,
}

/// Query accepted by the grouped endpoints.
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(default)]
pub struct StatisticsGroupQuery {
    pub range: StatisticsRange,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Case-insensitive group name and id search; whitespace separates OR
    /// terms and `+` joins adjacent terms with AND.
    pub q: Option<String>,
    /// Sort by `total_tokens` or `cost`; `-`/`+` prefixes select
    /// descending/ascending. Unknown fields are ignored and no ordering is
    /// applied when no valid field is given.
    pub sort: Option<String>,
}

/// Query accepted by the series endpoint.
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(default)]
pub struct StatisticsSeriesQuery {
    pub range: StatisticsRange,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub group_by: SeriesGroupBy,
}

/// Latency statistics of one duration, in milliseconds.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatisticsLatencyStats {
    pub avg_ms: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

/// Queue, TTFT and total latency statistics.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatisticsLatency {
    /// Time waiting for a scheduler slot.
    pub queue: StatisticsLatencyStats,
    /// Time from sending the request to the first output chunk.
    pub ttft: StatisticsLatencyStats,
    /// Full attempt duration (parse + queue + send + TTFT + output).
    pub total: StatisticsLatencyStats,
}

/// Metrics shared by every statistics response.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatisticsMetrics {
    pub requests: i64,
    /// Successful requests divided by `requests`; null when there were none.
    pub success_rate: Option<f64>,
    /// Sum of stored `input_tokens`. OpenAI counts cached tokens here;
    /// Anthropic does not.
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    /// Sum of the generated `total_tokens` column (input + output + cached).
    pub total_tokens: i64,
    /// Total cost in the global billing currency, as a decimal string.
    pub cost: Amount,
    /// Latency statistics for queue, TTFT and total.
    pub latency: StatisticsLatency,
}

/// Response of `GET /statistics/summary`.
#[derive(Debug, Serialize)]
pub struct StatisticsSummaryRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub currency: String,
    #[serde(flatten)]
    pub metrics: StatisticsMetrics,
}

/// One group of `GET /statistics/upstreams` or `/statistics/virtual-keys`.
#[derive(Debug, Serialize)]
pub struct StatisticsGroupRespData {
    /// Null for requests that failed before an upstream was chosen.
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    #[serde(flatten)]
    pub metrics: StatisticsMetrics,
}

/// Response of the grouped endpoints.
#[derive(Debug, Serialize)]
pub struct StatisticsGroupListRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub currency: String,
    /// Number of groups matching the filter, before pagination.
    pub total: u64,
    pub items: Vec<StatisticsGroupRespData>,
}

/// One bucket of one series.
#[derive(Debug, Serialize)]
pub struct StatisticsPointRespData {
    pub time: DateTime<Utc>,
    #[serde(flatten)]
    pub metrics: StatisticsMetrics,
}

/// One line of the series response.
#[derive(Debug, Serialize)]
pub struct StatisticsSeriesRespItem {
    /// Null for the overall series and for the unrouted upstream series.
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    pub points: Vec<StatisticsPointRespData>,
}

/// Response of `GET /statistics/series`.
#[derive(Debug, Serialize)]
pub struct StatisticsSeriesRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub range: StatisticsRange,
    pub bucket: StatisticsBucket,
    pub currency: String,
    pub series: Vec<StatisticsSeriesRespItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_range_bucket_mapping() {
        assert_eq!(StatisticsRange::H1.bucket(), StatisticsBucket::M1);
        assert_eq!(StatisticsRange::H12.bucket(), StatisticsBucket::M30);
        assert_eq!(StatisticsRange::Today.bucket(), StatisticsBucket::H1);
        assert_eq!(StatisticsRange::Week.bucket(), StatisticsBucket::H12);
        assert_eq!(StatisticsRange::Month.bucket(), StatisticsBucket::D1);
    }

    #[test]
    fn normal_bucket_labels() {
        assert_eq!(
            serde_json::to_string(&StatisticsBucket::M1).unwrap(),
            "\"1m\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsBucket::M30).unwrap(),
            "\"30m\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsBucket::H1).unwrap(),
            "\"1h\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsBucket::H12).unwrap(),
            "\"12h\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsBucket::D1).unwrap(),
            "\"1d\""
        );
    }

    #[test]
    fn normal_range_labels() {
        assert_eq!(
            serde_json::to_string(&StatisticsRange::H1).unwrap(),
            "\"1h\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsRange::H12).unwrap(),
            "\"12h\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsRange::Today).unwrap(),
            "\"today\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsRange::Week).unwrap(),
            "\"week\""
        );
        assert_eq!(
            serde_json::to_string(&StatisticsRange::Month).unwrap(),
            "\"month\""
        );
    }

    #[test]
    fn normal_metrics_default() {
        let metrics = StatisticsMetrics::default();
        assert_eq!(metrics.requests, 0);
        assert_eq!(metrics.success_rate, None);
        assert_eq!(metrics.cost.to_string(), "0");
        assert_eq!(metrics.latency.queue.avg_ms, None);
        assert_eq!(metrics.latency.ttft.p95_ms, None);
        assert_eq!(metrics.latency.total.p99_ms, None);
    }
}
