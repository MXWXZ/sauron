use std::time::Duration;

use actix_cloud::{
    actix_web::web::Data,
    chrono::{DateTime, Duration as ChronoDuration, DurationRound, Utc},
    tokio::time::sleep,
    tracing::warn,
};

use super::scheduler_repo;
use crate::api::Sauron;

/// Sampling period of scheduler statistics; samples are aligned to minute
/// bounds.
const SAMPLE_INTERVAL: ChronoDuration = ChronoDuration::minutes(1);

/// Start the background sampler writing one sample per upstream per minute.
///
/// Every instance may run it; the unique `(upstream, minute)` index keeps the
/// first sample written for each minute.
pub(crate) fn start(sauron: Data<Sauron>) {
    actix_cloud::tokio::spawn(async move {
        loop {
            sleep(next_sample_delay()).await;
            let at = truncate_to_minute(Utc::now());
            let result = async {
                let loads = sauron.scheduler.stats().await.map_err(anyhow::Error::new)?;
                scheduler_repo::sample(&sauron.db.conn, at, &loads).await
            }
            .await;
            if let Err(err) = result {
                warn!(error = %err, "failed to sample scheduler statistics");
            }
        }
    });
}

/// Truncate `value` to the start of its sampling minute.
fn truncate_to_minute(value: DateTime<Utc>) -> DateTime<Utc> {
    value.duration_trunc(SAMPLE_INTERVAL).unwrap_or(value)
}

/// Time until the next minute boundary.
fn next_sample_delay() -> Duration {
    let now = Utc::now();
    (truncate_to_minute(now + SAMPLE_INTERVAL) - now)
        .to_std()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_sample_delay_stays_within_one_minute() {
        let delay = next_sample_delay();
        assert!(!delay.is_zero());
        assert!(delay <= Duration::from_secs(60), "{delay:?}");
    }
}
