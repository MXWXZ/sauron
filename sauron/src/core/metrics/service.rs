//! Metric collection and Prometheus encoding for `GET /metrics`.
//!
//! Every scrape builds a fresh registry from the live scheduler/breaker state
//! and from aggregate queries over completed request logs. Business metrics
//! cover the last 24 hours, so they are gauges and may rise or fall between
//! scrapes.

use std::sync::Arc;

use actix_cloud::{
    chrono::{DateTime, Duration as ChronoDuration, Utc},
    memorydb::MemoryDB,
    state::GlobalState,
    tokio::runtime::Handle,
};
use anyhow::Result;
use futures_util::future::{join, join_all};
use prometheus::{Encoder, Gauge, GaugeVec, IntGauge, IntGaugeVec, Opts, Registry, TextEncoder};

use crate::{
    api::Sauron,
    core::{
        statistics::{StatisticsQuery, scheduler_repo, service::StatisticsService},
        upstream_health,
    },
};

struct UpstreamSnapshot {
    name: String,
    enabled: bool,
    max_concurrency: i32,
    in_flight: i32,
    queued: i32,
    failure_count: i32,
    cooldown_seconds: i64,
}

struct BusinessSnapshot {
    requests: i64,
    success_ratio: Option<f64>,
    input_tokens: i64,
    cached_tokens: i64,
    output_tokens: i64,
    output_tps: Option<f64>,
    cost: f64,
    currency: String,
}

struct ProcessSnapshot {
    version: &'static str,
    uptime_seconds: i64,
    tokio_workers: i64,
    tokio_alive_tasks: i64,
}

struct Snapshot {
    upstreams: Vec<UpstreamSnapshot>,
    business: BusinessSnapshot,
    process: ProcessSnapshot,
}

/// One labeled per-upstream gauge: name, help and the value accessor.
type UpstreamFamily = (&'static str, &'static str, fn(&UpstreamSnapshot) -> i64);

/// Collect the current runtime state and encode it in the Prometheus text
/// format.
pub(super) async fn render(sauron: &Sauron, global: &GlobalState) -> Result<Vec<u8>> {
    let (upstreams, business) = join(
        collect_upstreams(sauron, &global.memorydb),
        collect_business(sauron),
    )
    .await;
    let snapshot = Snapshot {
        upstreams: upstreams?,
        business: business?,
        process: collect_process(*global.server.start_time.read()),
    };
    encode(&snapshot)
}

async fn collect_upstreams(
    sauron: &Sauron,
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<Vec<UpstreamSnapshot>> {
    let (loads, rows) = join(
        sauron.scheduler.stats(),
        scheduler_repo::upstreams(&sauron.db.conn, None),
    )
    .await;
    let loads = loads?;
    let rows = rows?;
    let healths = join_all(
        rows.iter()
            .map(|row| upstream_health::get(memorydb, row.id)),
    )
    .await;
    let now = Utc::now();
    let mut snapshots = Vec::with_capacity(rows.len());
    for (row, health) in rows.into_iter().zip(healths) {
        let load = loads.get(&row.id);
        snapshots.push(UpstreamSnapshot {
            name: row.name,
            enabled: row.enable,
            max_concurrency: row.max_concurrency,
            in_flight: load.map_or(0, |load| load.in_flight),
            queued: load.map_or(0, |load| load.queued),
            failure_count: health.failure_count,
            cooldown_seconds: health
                .cooldown_until
                .map_or(0, |until| (until - now).num_seconds().max(0)),
        });
    }
    Ok(snapshots)
}

async fn collect_business(sauron: &Sauron) -> Result<BusinessSnapshot> {
    let now = Utc::now();
    let from = now - ChronoDuration::hours(24);
    let summary = StatisticsService::new(&sauron.db.conn)
        .summary(StatisticsQuery { from, to: now })
        .await?;
    Ok(BusinessSnapshot {
        requests: summary.metrics.requests,
        success_ratio: summary.metrics.success_rate,
        input_tokens: summary.metrics.input_tokens,
        cached_tokens: summary.metrics.cached_tokens,
        output_tokens: summary.metrics.output_tokens,
        output_tps: summary.metrics.output_tps,
        cost: f64::try_from(summary.metrics.cost.decimal())?,
        currency: summary.currency,
    })
}

fn collect_process(started_at: DateTime<Utc>) -> ProcessSnapshot {
    let metrics = Handle::current().metrics();
    ProcessSnapshot {
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: (Utc::now() - started_at).num_seconds().max(0),
        tokio_workers: i64::try_from(metrics.num_workers()).unwrap_or(i64::MAX),
        tokio_alive_tasks: i64::try_from(metrics.num_alive_tasks()).unwrap_or(i64::MAX),
    }
}

/// Encode `snapshot` as Prometheus text exposition.
fn encode(snapshot: &Snapshot) -> Result<Vec<u8>> {
    let registry = Registry::new();

    let upstream_families: [UpstreamFamily; 7] = [
        (
            "sauron_upstream_enabled",
            "Whether the upstream is enabled",
            |upstream| if upstream.enabled { 1 } else { 0 },
        ),
        (
            "sauron_upstream_max_concurrency",
            "Configured scheduler concurrency; 0 means unlimited",
            |upstream| i64::from(upstream.max_concurrency),
        ),
        (
            "sauron_upstream_in_flight",
            "In-flight gateway requests of the upstream",
            |upstream| i64::from(upstream.in_flight),
        ),
        (
            "sauron_upstream_queued",
            "Attempts waiting for a scheduler slot of the upstream",
            |upstream| i64::from(upstream.queued),
        ),
        (
            "sauron_upstream_failure_count",
            "Consecutive failed requests since the last upstream success",
            |upstream| i64::from(upstream.failure_count),
        ),
        (
            "sauron_upstream_cooling",
            "Whether the upstream breaker is cooling down",
            |upstream| if upstream.cooldown_seconds > 0 { 1 } else { 0 },
        ),
        (
            "sauron_upstream_cooldown_seconds",
            "Remaining breaker cooldown of the upstream, in seconds",
            |upstream| upstream.cooldown_seconds,
        ),
    ];
    let mut upstream_gauges = Vec::with_capacity(upstream_families.len());
    for (name, help, value) in upstream_families {
        let gauge = IntGaugeVec::new(Opts::new(name, help), &["upstream"])?;
        registry.register(Box::new(gauge.clone()))?;
        upstream_gauges.push((gauge, value));
    }
    for upstream in &snapshot.upstreams {
        for (gauge, value) in &upstream_gauges {
            gauge
                .with_label_values(&[upstream.name.as_str()])
                .set(value(upstream));
        }
    }

    let business_gauges: [(&str, &str, i64); 4] = [
        (
            "sauron_gateway_requests_24h",
            "Completed gateway requests in the last 24 hours",
            snapshot.business.requests,
        ),
        (
            "sauron_gateway_input_tokens_24h",
            "Input tokens of completed gateway requests in the last 24 hours",
            snapshot.business.input_tokens,
        ),
        (
            "sauron_gateway_cached_tokens_24h",
            "Cached input tokens of completed gateway requests in the last 24 hours",
            snapshot.business.cached_tokens,
        ),
        (
            "sauron_gateway_output_tokens_24h",
            "Output tokens of completed gateway requests in the last 24 hours",
            snapshot.business.output_tokens,
        ),
    ];
    for (name, help, value) in business_gauges {
        let gauge = IntGauge::new(name, help)?;
        gauge.set(value);
        registry.register(Box::new(gauge))?;
    }
    let cost = GaugeVec::new(
        Opts::new(
            "sauron_gateway_cost_24h",
            "Total cost of completed gateway requests in the last 24 hours",
        ),
        &["currency"],
    )?;
    cost.with_label_values(&[snapshot.business.currency.as_str()])
        .set(snapshot.business.cost);
    registry.register(Box::new(cost))?;
    if let Some(ratio) = snapshot.business.success_ratio {
        let success_ratio = Gauge::new(
            "sauron_gateway_success_ratio",
            "Successful completed requests divided by all completed requests in the last 24 hours",
        )?;
        success_ratio.set(ratio);
        registry.register(Box::new(success_ratio))?;
    }
    if let Some(tps) = snapshot.business.output_tps {
        let output_tps = Gauge::new(
            "sauron_gateway_output_tps_24h",
            "Output tokens per second in the last 24 hours",
        )?;
        output_tps.set(tps);
        registry.register(Box::new(output_tps))?;
    }

    let process_gauges: [(&str, &str, i64); 3] = [
        (
            "sauron_uptime_seconds",
            "Seconds since the server started",
            snapshot.process.uptime_seconds,
        ),
        (
            "sauron_tokio_workers",
            "Worker threads of the current Tokio runtime",
            snapshot.process.tokio_workers,
        ),
        (
            "sauron_tokio_alive_tasks",
            "Alive tasks of the current Tokio runtime",
            snapshot.process.tokio_alive_tasks,
        ),
    ];
    for (name, help, value) in process_gauges {
        let gauge = IntGauge::new(name, help)?;
        gauge.set(value);
        registry.register(Box::new(gauge))?;
    }
    let build_info = IntGaugeVec::new(
        Opts::new("sauron_build_info", "Build information"),
        &["version"],
    )?;
    build_info
        .with_label_values(&[snapshot.process.version])
        .set(1);
    registry.register(Box::new(build_info))?;

    let mut buffer = Vec::new();
    TextEncoder::new().encode(&registry.gather(), &mut buffer)?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            upstreams: vec![UpstreamSnapshot {
                name: "openai".to_owned(),
                enabled: true,
                max_concurrency: 4,
                in_flight: 2,
                queued: 1,
                failure_count: 3,
                cooldown_seconds: 7,
            }],
            business: BusinessSnapshot {
                requests: 10,
                success_ratio: Some(0.9),
                input_tokens: 100,
                cached_tokens: 20,
                output_tokens: 30,
                output_tps: Some(12.5),
                cost: 1.25,
                currency: "CNY".to_owned(),
            },
            process: ProcessSnapshot {
                version: "1.0.0",
                uptime_seconds: 60,
                tokio_workers: 4,
                tokio_alive_tasks: 2,
            },
        }
    }

    #[test]
    fn encodes_every_metric_family() {
        let body = String::from_utf8(encode(&snapshot()).unwrap()).unwrap();
        assert!(body.contains("sauron_upstream_enabled{upstream=\"openai\"} 1"));
        assert!(body.contains("sauron_upstream_in_flight{upstream=\"openai\"} 2"));
        assert!(body.contains("sauron_upstream_queued{upstream=\"openai\"} 1"));
        assert!(body.contains("sauron_upstream_failure_count{upstream=\"openai\"} 3"));
        assert!(body.contains("sauron_upstream_cooling{upstream=\"openai\"} 1"));
        assert!(body.contains("sauron_upstream_cooldown_seconds{upstream=\"openai\"} 7"));
        assert!(body.contains("sauron_gateway_requests_24h 10"));
        assert!(body.contains("sauron_gateway_input_tokens_24h 100"));
        assert!(body.contains("sauron_gateway_cached_tokens_24h 20"));
        assert!(body.contains("sauron_gateway_output_tokens_24h 30"));
        assert!(body.contains("sauron_gateway_cost_24h{currency=\"CNY\"} 1.25"));
        assert!(body.contains("sauron_gateway_success_ratio 0.9"));
        assert!(body.contains("sauron_gateway_output_tps_24h 12.5"));
        assert!(body.contains("sauron_build_info{version=\"1.0.0\"} 1"));
        assert!(body.contains("sauron_uptime_seconds 60"));
        assert!(body.contains("sauron_tokio_workers 4"));
        assert!(body.contains("sauron_tokio_alive_tasks 2"));
    }

    #[test]
    fn omits_success_ratio_without_completed_requests() {
        let mut snapshot = snapshot();
        snapshot.business.requests = 0;
        snapshot.business.success_ratio = None;
        let body = String::from_utf8(encode(&snapshot).unwrap()).unwrap();
        assert!(!body.contains("sauron_gateway_success_ratio"));
        assert!(body.contains("sauron_gateway_requests_24h 0"));
    }
}
