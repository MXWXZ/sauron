pub mod api;
mod mcp_repo;
mod repo;
pub(crate) mod sampler;
pub(crate) mod scheduler_repo;
pub mod service;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::billing::Amount;

/// Aggregation unit requested by the series endpoint.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum StatisticsGrain {
    #[serde(rename = "m")]
    Minute,
    #[serde(rename = "h")]
    Hour,
    #[serde(rename = "d")]
    Day,
}

impl StatisticsGrain {
    /// Length of one grain unit in microseconds.
    pub const fn micros(self) -> i64 {
        match self {
            Self::Minute => 60 * 1_000_000,
            Self::Hour => 60 * 60 * 1_000_000,
            Self::Day => 24 * 60 * 60 * 1_000_000,
        }
    }

    /// PostgreSQL interval unit.
    const fn unit(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }

    /// Short label suffix used in responses.
    const fn suffix(self) -> &'static str {
        match self {
            Self::Minute => "m",
            Self::Hour => "h",
            Self::Day => "d",
        }
    }
}

/// Effective series window after enforcing the point limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EffectiveGrain {
    pub grain: StatisticsGrain,
    /// Multiplier applied to the requested grain, at least 1.
    pub factor: i64,
}

impl EffectiveGrain {
    pub(crate) const fn micros(self) -> i64 {
        self.grain.micros() * self.factor
    }

    /// PostgreSQL interval literal used by `date_bin`.
    pub(crate) fn sql_interval(self) -> String {
        let unit = self.grain.unit();
        if self.factor == 1 {
            format!("1 {unit}")
        } else {
            format!("{} {unit}s", self.factor)
        }
    }

    /// Label returned to the client, such as `1m`, `2h` or `3d`.
    pub(crate) fn label(self) -> String {
        format!("{}{}", self.factor, self.grain.suffix())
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

/// Dimension of the MCP series endpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum McpSeriesGroupBy {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "upstream")]
    Upstream,
    #[serde(rename = "virtual_key")]
    VirtualKey,
    #[serde(rename = "tool")]
    Tool,
}

/// Query accepted by the summary endpoint.
#[derive(Debug, Deserialize, Validate)]
pub struct StatisticsQuery {
    /// Inclusive lower bound.
    pub from: DateTime<Utc>,
    /// Exclusive upper bound.
    pub to: DateTime<Utc>,
}

/// Query accepted by the grouped endpoints.
#[derive(Debug, Deserialize, Validate)]
pub struct StatisticsGroupQuery {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Case-insensitive group name and id search; whitespace separates OR
    /// terms and `+` joins adjacent terms with AND.
    pub q: Option<String>,
    /// Endpoint-specific sort field, such as `requests`/`total_tokens`/`cost`/
    /// `output_tps` for requests or `requests`/`success_rate`/`latency` for
    /// MCPs; `-`/`+` prefixes select descending/ascending. Unknown fields are
    /// ignored and no ordering is applied when no valid field is given.
    pub sort: Option<String>,
}

/// Query accepted by the series endpoint.
#[derive(Debug, Deserialize, Validate)]
pub struct StatisticsSeriesQuery {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Requested aggregation unit; automatically enlarged when the window
    /// produces more than the maximum number of points.
    pub grain: StatisticsGrain,
    #[serde(default)]
    pub group_by: SeriesGroupBy,
    /// Group id; required when `group_by` is not `none`, ignored otherwise.
    pub id: Option<HyUuid>,
}

/// Query accepted by the MCP series endpoint.
#[derive(Debug, Deserialize, Validate)]
pub struct McpStatisticsSeriesQuery {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Requested aggregation unit; automatically enlarged when the window
    /// produces more than the maximum number of points.
    pub grain: StatisticsGrain,
    #[serde(default)]
    pub group_by: McpSeriesGroupBy,
    /// Upstream MCP id; required when `group_by` is not `none`.
    pub id: Option<HyUuid>,
    /// Tool name; required when `group_by` is `tool`.
    pub tool: Option<String>,
}

/// Latency statistics of one duration, in milliseconds.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatisticsLatencyStats {
    pub avg_ms: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

impl StatisticsLatencyStats {
    /// Replace missing values with zero for chart series.
    fn zero_fill(&mut self) {
        self.avg_ms = Some(self.avg_ms.unwrap_or(0.0));
        self.p50_ms = Some(self.p50_ms.unwrap_or(0.0));
        self.p95_ms = Some(self.p95_ms.unwrap_or(0.0));
        self.p99_ms = Some(self.p99_ms.unwrap_or(0.0));
    }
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
    /// Sum of stored `input_tokens`; cached tokens are excluded for every
    /// provider.
    pub input_tokens: i64,
    pub cached_tokens: i64,
    pub output_tokens: i64,
    /// Sum of the generated `total_tokens` column (input + output + cached).
    pub total_tokens: i64,
    /// Output tokens per second over completed requests with a measurable
    /// output duration; null when none.
    pub output_tps: Option<f64>,
    /// Total cost in the global billing currency, as a decimal string.
    pub cost: Amount,
    /// Latency statistics for queue, TTFT and total.
    pub latency: StatisticsLatency,
}

/// Response of `GET /statistics/requests/summary`.
#[derive(Debug, Serialize)]
pub struct StatisticsSummaryRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub currency: String,
    #[serde(flatten)]
    pub metrics: StatisticsMetrics,
}

/// One group of `GET /statistics/requests/upstreams` or
/// `/statistics/requests/virtual-keys`.
#[derive(Debug, Serialize)]
pub struct StatisticsGroupRespData {
    /// Group id; the unrouted upstream group is excluded from results.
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
    /// Null for the overall series.
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    pub points: Vec<StatisticsPointRespData>,
}

/// Response of `GET /statistics/requests/series`.
#[derive(Debug, Serialize)]
pub struct StatisticsSeriesRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Effective aggregation window, such as `1m`, `2h` or `3d`.
    pub grain: String,
    pub currency: String,
    pub series: Vec<StatisticsSeriesRespItem>,
}

/// Metrics shared by every MCP statistics response.
#[derive(Clone, Debug, Default, Serialize)]
pub struct McpStatisticsMetrics {
    pub requests: i64,
    /// Successful tool calls divided by `requests`; null when there were none.
    pub success_rate: Option<f64>,
    /// Latency statistics of `duration_ms`.
    pub latency: StatisticsLatencyStats,
}

/// Response of `GET /statistics/mcps/summary`.
#[derive(Debug, Serialize)]
pub struct McpStatisticsSummaryRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    #[serde(flatten)]
    pub metrics: McpStatisticsMetrics,
}

/// One group of `GET /statistics/mcps/upstreams`, `/virtual-keys` or `/tools`.
///
/// Tool groups use the upstream MCP id as `id`, `<mcp name>.<tool name>` as
/// `name`, and the tool name as `tool`.
#[derive(Debug, Serialize)]
pub struct McpStatisticsGroupRespData {
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    /// Tool name for tool groups; null for upstream and virtual-key groups.
    pub tool: Option<String>,
    #[serde(flatten)]
    pub metrics: McpStatisticsMetrics,
}

/// Response of the grouped MCP statistics endpoints.
#[derive(Debug, Serialize)]
pub struct McpStatisticsGroupListRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Number of groups matching the filter, before pagination.
    pub total: u64,
    pub items: Vec<McpStatisticsGroupRespData>,
}

/// One bucket of one MCP series.
#[derive(Debug, Serialize)]
pub struct McpStatisticsPointRespData {
    pub time: DateTime<Utc>,
    #[serde(flatten)]
    pub metrics: McpStatisticsMetrics,
}

/// One line of the MCP series response.
#[derive(Debug, Serialize)]
pub struct McpStatisticsSeriesRespItem {
    /// Null for the overall series.
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    pub points: Vec<McpStatisticsPointRespData>,
}

/// Response of `GET /statistics/mcps/series`.
#[derive(Debug, Serialize)]
pub struct McpStatisticsSeriesRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Effective aggregation window, such as `1m`, `2h` or `3d`.
    pub grain: String,
    pub series: Vec<McpStatisticsSeriesRespItem>,
}

/// Dimension of the scheduler series endpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum SchedulerSeriesGroupBy {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "upstream")]
    Upstream,
}

/// Query accepted by the scheduler upstream list endpoint.
#[derive(Debug, Deserialize, Validate)]
pub struct SchedulerUpstreamListQuery {
    /// Case-insensitive upstream name and id search; whitespace separates OR
    /// terms and `+` joins adjacent terms with AND.
    pub q: Option<String>,
    /// Sort field (`name`/`load`/`in_flight`/`queued`), with `-`/`+` prefixes
    /// for descending/ascending. Unknown fields are ignored.
    pub sort: Option<String>,
}

/// Query accepted by the scheduler series endpoint.
#[derive(Debug, Deserialize, Validate)]
pub struct SchedulerStatisticsSeriesQuery {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Requested aggregation unit; automatically enlarged when the window
    /// produces more than the maximum number of points.
    pub grain: StatisticsGrain,
    #[serde(default)]
    pub group_by: SchedulerSeriesGroupBy,
    /// Upstream LLM id; required when `group_by` is `upstream`.
    pub id: Option<HyUuid>,
}

/// Response of `GET /statistics/scheduler/summary`.
#[derive(Debug, Serialize)]
pub struct SchedulerSummaryRespData {
    /// In-flight gateway attempts across all upstreams, including unlimited
    /// ones.
    pub total_in_flight: i64,
    /// In-flight attempts of upstreams with a concurrency limit.
    pub limited_in_flight: i64,
    /// Attempts waiting for a scheduler slot.
    pub queued: i64,
    /// Sum of `max_concurrency` over all upstream LLMs.
    pub total_concurrency: i64,
    /// `limited_in_flight / total_concurrency`; 0 when no upstream is limited.
    pub load: f64,
    /// Number of configured upstream LLMs.
    pub upstreams: u64,
    /// Number of upstreams with unlimited concurrency.
    pub unlimited_upstreams: u64,
}

/// One upstream row of `GET /statistics/scheduler/upstreams`.
#[derive(Debug, Serialize)]
pub struct SchedulerUpstreamRespData {
    pub id: HyUuid,
    pub name: String,
    pub enable: bool,
    /// `0` means unlimited.
    pub max_concurrency: i32,
    /// In-flight gateway attempts of the upstream.
    pub in_flight: i64,
    pub queued: i64,
    /// `in_flight / max_concurrency`; 0 when the upstream is unlimited.
    pub load: f64,
}

/// Response of `GET /statistics/scheduler/upstreams`.
#[derive(Debug, Serialize)]
pub struct SchedulerUpstreamListRespData {
    pub total: u64,
    pub items: Vec<SchedulerUpstreamRespData>,
}

/// Scheduler load metrics of one series bucket.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SchedulerPointMetrics {
    pub in_flight_avg: f64,
    pub in_flight_max: i64,
    pub queued_avg: f64,
    pub queued_max: i64,
    /// Average slot load over the bucket: in-flight attempts of slot-limited
    /// upstreams divided by their total concurrency; 0 when no upstream is
    /// limited.
    pub load_avg: f64,
    /// Peak slot load over the bucket; 0 when no upstream is limited.
    pub load_max: f64,
}

/// One bucket of one scheduler series.
#[derive(Debug, Serialize)]
pub struct SchedulerPointRespData {
    pub time: DateTime<Utc>,
    #[serde(flatten)]
    pub metrics: SchedulerPointMetrics,
}

/// One line of the scheduler series response.
#[derive(Debug, Serialize)]
pub struct SchedulerSeriesRespItem {
    /// Null for the overall series.
    pub id: Option<HyUuid>,
    pub name: Option<String>,
    pub points: Vec<SchedulerPointRespData>,
}

/// Response of `GET /statistics/scheduler/series`.
#[derive(Debug, Serialize)]
pub struct SchedulerSeriesRespData {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Effective aggregation window, such as `1m`, `2h` or `3d`.
    pub grain: String,
    pub series: Vec<SchedulerSeriesRespItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_grain_serialization_and_labels() {
        assert_eq!(
            serde_json::from_str::<StatisticsGrain>("\"m\"").unwrap(),
            StatisticsGrain::Minute
        );
        assert_eq!(
            serde_json::from_str::<StatisticsGrain>("\"h\"").unwrap(),
            StatisticsGrain::Hour
        );
        assert_eq!(
            serde_json::from_str::<StatisticsGrain>("\"d\"").unwrap(),
            StatisticsGrain::Day
        );

        let grain = EffectiveGrain {
            grain: StatisticsGrain::Minute,
            factor: 1,
        };
        assert_eq!(grain.label(), "1m");
        assert_eq!(grain.sql_interval(), "1 minute");

        let grain = EffectiveGrain {
            grain: StatisticsGrain::Hour,
            factor: 2,
        };
        assert_eq!(grain.label(), "2h");
        assert_eq!(grain.sql_interval(), "2 hours");

        let grain = EffectiveGrain {
            grain: StatisticsGrain::Day,
            factor: 3,
        };
        assert_eq!(grain.label(), "3d");
        assert_eq!(grain.sql_interval(), "3 days");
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
