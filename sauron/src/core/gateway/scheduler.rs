//! Gateway request scheduler.

use std::{collections::VecDeque, sync::Mutex};

use actix_cloud::tokio::sync::oneshot;

/// Scheduler shared by every gateway request.
///
/// Requests enqueue themselves through [`Scheduler::wait`] and park until
/// woken. The wake-up policy is currently "wake on enqueue", so requests pass
/// through the queue without waiting; the FIFO wake signals are the
/// placeholder for real scheduling.
#[derive(Default)]
pub struct Scheduler {
    /// Wake signals of waiting requests, oldest first.
    queue: Mutex<VecDeque<oneshot::Sender<()>>>,
}

impl Scheduler {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Enqueue the calling request and wait until it is woken.
    pub(crate) async fn wait(&self) {
        let (tx, rx) = oneshot::channel();
        self.queue
            .lock()
            .expect("scheduler queue poisoned")
            .push_back(tx);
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
            .pop_front();
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use actix_cloud::tokio;

    use super::Scheduler;

    #[actix_cloud::tokio::test]
    async fn wakes_every_waiting_request() {
        let scheduler = Arc::new(Scheduler::new());
        let waiters = (0..8)
            .map(|_| {
                let scheduler = scheduler.clone();
                tokio::spawn(async move { scheduler.wait().await })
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
