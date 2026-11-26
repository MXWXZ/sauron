//! Gateway request scheduler.

use std::{collections::VecDeque, sync::Mutex};

use actix_cloud::tokio::sync::oneshot;
use actix_cloud_extra::HyUuid;

/// Parameters of one queued gateway request.
///
/// The scheduler currently wakes every enqueued request immediately. Real
/// per-upstream concurrency control and priority ordering will use these
/// fields; the gateway intentionally does not enforce concurrency itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScheduleRequest {
    /// Effective priority; lower values are higher priority.
    #[allow(dead_code)]
    pub priority: i32,
    /// Upstream that will receive the request.
    #[allow(dead_code)]
    pub upstream_id: HyUuid,
    /// Concurrency limit of the upstream; `0` means unlimited.
    #[allow(dead_code)]
    pub max_concurrency: i32,
}

impl ScheduleRequest {
    pub(crate) fn new(priority: i32, upstream_id: HyUuid, max_concurrency: i32) -> Self {
        Self {
            priority,
            upstream_id,
            max_concurrency,
        }
    }
}

/// Scheduler shared by every gateway request.
///
/// Requests enqueue themselves through [`Scheduler::wait`] and park until
/// woken. The wake-up policy is currently "wake on enqueue", so requests pass
/// through the queue without waiting; the FIFO wake signals are the
/// placeholder for real scheduling.
#[derive(Default)]
pub struct Scheduler {
    /// Wake signals of waiting requests, oldest first.
    queue: Mutex<VecDeque<(ScheduleRequest, oneshot::Sender<()>)>>,
}

impl Scheduler {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Enqueue the calling request and wait until it is woken.
    pub(crate) async fn wait(&self, schedule: ScheduleRequest) {
        let (tx, rx) = oneshot::channel();
        self.queue
            .lock()
            .expect("scheduler queue poisoned")
            .push_back((schedule, tx));
        self.wake();
        rx.await.expect("scheduler wake signal dropped");
    }

    /// Wake the oldest waiting request.
    ///
    /// The current policy wakes immediately after every enqueue; real
    /// scheduling will decide when to wake requests.
    fn wake(&self) {
        let tx = self
            .queue
            .lock()
            .expect("scheduler queue poisoned")
            .pop_front()
            .map(|(_, tx)| tx);
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use actix_cloud::tokio;
    use actix_cloud_extra::HyUuid;

    use super::{ScheduleRequest, Scheduler};

    fn request(priority: i32) -> ScheduleRequest {
        ScheduleRequest::new(priority, HyUuid::new(), 0)
    }

    #[actix_cloud::tokio::test]
    async fn wakes_every_waiting_request() {
        let scheduler = Arc::new(Scheduler::new());
        let waiters = (0..8)
            .map(|index| {
                let scheduler = scheduler.clone();
                tokio::spawn(async move { scheduler.wait(request(index)).await })
            })
            .collect::<Vec<_>>();
        for waiter in waiters {
            tokio::time::timeout(Duration::from_secs(1), waiter)
                .await
                .expect("scheduler did not wake a waiting request")
                .expect("scheduler waiter panicked");
        }
    }
}
