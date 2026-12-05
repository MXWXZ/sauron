//! Gateway request scheduler.
//!
//! Every attempt against an upstream with a concurrency limit acquires one of
//! its `max_concurrency` slots. With `N` slots, `N-1` are priority-ordered by
//! `(priority, arrival)` and the last is shared FIFO, preferring lower-priority
//! waiters so low-priority traffic is not starved by same-priority leftovers.
//! Unlimited upstreams (`0`) never queue; their attempts only record a TTL
//! occupancy marker so statistics and metrics can report their in-flight count.
//!
//! State lives in the shared MemoryDB (`scheduler:<upstream>:*`) so instances
//! coordinate; ordering is strongest within one process and best effort across
//! processes because MemoryDB has no compare-and-set. A slot is held until the
//! upstream output ends, and its lease expires after the upstream timeout plus
//! three seconds, also releasing slots left by crashed instances.

mod store;

use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use actix_cloud::{
    memorydb::{MemoryDB, MemoryDBError},
    tokio::{
        self,
        sync::{Mutex as AsyncMutex, Notify},
    },
    tracing::{debug, warn},
};
use actix_cloud_extra::HyUuid;

/// Parameters of one queued gateway attempt.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScheduleRequest {
    /// Effective priority; lower values are higher priority.
    priority: i32,
    /// Upstream that will receive the request.
    upstream_id: HyUuid,
    /// Concurrency limit of the upstream; `0` means unlimited.
    max_concurrency: i32,
    /// Hard upper bound of one slot holding, normally the upstream timeout
    /// plus three seconds.
    lease: Duration,
}

impl ScheduleRequest {
    pub(crate) fn new(
        priority: i32,
        upstream_id: HyUuid,
        max_concurrency: i32,
        lease: Duration,
    ) -> Self {
        Self {
            priority,
            upstream_id,
            max_concurrency,
            lease,
        }
    }
}

/// Error of a failed scheduler operation.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SchedulerError {
    /// The shared scheduler storage failed; the request is rejected.
    #[error(transparent)]
    Storage(#[from] MemoryDBError),
}

/// Timings of the scheduler loop.
#[derive(Clone, Copy, Debug)]
struct Timings {
    /// Version-poll interval of a queued request.
    poll: Duration,
    /// Maximum age of the cached snapshot when the state did not change.
    fallback_refresh: Duration,
    /// Minimum interval between two scans triggered by version changes.
    min_refresh: Duration,
    /// TTL of a waiting-attempt key.
    wait_ttl: Duration,
    /// Interval at which a waiting request refreshes its key.
    heartbeat: Duration,
    /// Interval of the slot repair task.
    repair: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(100),
            fallback_refresh: Duration::from_secs(1),
            min_refresh: Duration::from_millis(25),
            wait_ttl: Duration::from_secs(15),
            heartbeat: Duration::from_secs(5),
            repair: Duration::from_secs(1),
        }
    }
}

/// Per-process state of one upstream.
struct LocalUpstream {
    notify: Notify,
    waiters: AtomicUsize,
    /// Cached snapshot of the shared state; the mutex also serializes the
    /// scheduling decisions of all local waiters.
    schedule: AsyncMutex<Option<Arc<store::Snapshot>>>,
}

impl LocalUpstream {
    fn new() -> Self {
        Self {
            notify: Notify::new(),
            waiters: AtomicUsize::new(0),
            schedule: AsyncMutex::new(None),
        }
    }
}

/// Local registries shared by all workers of this process.
#[derive(Default)]
struct Locals {
    upstreams: Mutex<HashMap<HyUuid, Arc<LocalUpstream>>>,
}

impl Locals {
    /// Register one local waiter and return its upstream state.
    fn register(&self, upstream_id: HyUuid) -> Arc<LocalUpstream> {
        let mut upstreams = self.upstreams.lock().expect("scheduler locals poisoned");
        let local = upstreams
            .entry(upstream_id)
            .or_insert_with(|| Arc::new(LocalUpstream::new()))
            .clone();
        local.waiters.fetch_add(1, Ordering::AcqRel);
        local
    }

    /// Unregister one local waiter.
    fn unregister(&self, upstream_id: HyUuid) {
        let mut upstreams = self.upstreams.lock().expect("scheduler locals poisoned");
        let Some(local) = upstreams.get(&upstream_id) else {
            return;
        };
        if local.waiters.fetch_sub(1, Ordering::AcqRel) == 1 {
            upstreams.remove(&upstream_id);
        }
    }

    /// Wake every local waiter of `upstream_id`.
    fn notify(&self, upstream_id: HyUuid) {
        let local = self
            .upstreams
            .lock()
            .expect("scheduler locals poisoned")
            .get(&upstream_id)
            .cloned();
        if let Some(local) = local {
            local.notify.notify_waiters();
        }
    }

    /// Upstreams that currently have local waiters.
    fn upstreams(&self) -> Vec<HyUuid> {
        self.upstreams
            .lock()
            .expect("scheduler locals poisoned")
            .keys()
            .copied()
            .collect()
    }
}

/// Removes the local registration of one waiter on drop.
struct LocalRegistration {
    locals: Arc<Locals>,
    upstream_id: HyUuid,
}

impl Drop for LocalRegistration {
    fn drop(&mut self) {
        self.locals.unregister(self.upstream_id);
    }
}

/// Deletes a queued waiter key when the handler future is cancelled.
struct WaitGuard {
    memorydb: Arc<dyn MemoryDB>,
    locals: Arc<Locals>,
    upstream_id: HyUuid,
    key: String,
    armed: bool,
}

impl WaitGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let memorydb = self.memorydb.clone();
        let locals = self.locals.clone();
        let upstream_id = self.upstream_id;
        let key = self.key.clone();
        spawn_best_effort(async move {
            if let Err(err) = memorydb.del(&key).await {
                warn!(
                    upstream = %upstream_id,
                    error = %err,
                    "failed to remove scheduler waiter key"
                );
            }
            if let Err(err) = memorydb.incr(&store::state_key(upstream_id)).await {
                warn!(
                    upstream = %upstream_id,
                    error = %err,
                    "failed to bump scheduler state"
                );
            }
            locals.notify(upstream_id);
        });
    }
}

/// Current scheduler load of one upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SchedulerLoad {
    pub upstream_id: HyUuid,
    /// In-flight gateway attempts: occupied slots of a limited upstream and
    /// tracked occupancy markers of an unlimited one.
    pub in_flight: i32,
    /// Attempts waiting for a scheduler slot.
    pub queued: i32,
}

impl SchedulerLoad {
    /// Whether an upstream with `max_concurrency` has no free slot. Unlimited
    /// upstreams (`0`) are never saturated.
    pub(crate) fn saturated(self, max_concurrency: i32) -> bool {
        max_concurrency > 0 && self.in_flight >= max_concurrency
    }
}

/// An acquired slot, released when dropped.
pub(crate) struct SlotLease {
    inner: Option<SlotLeaseInner>,
}

/// What a lease holds in the shared scheduler state.
enum LeaseKind {
    /// A slot of a concurrency-limited upstream.
    Slot { slot_key: String, lease_key: String },
    /// Occupancy marker of an unlimited upstream; `None` when the marker
    /// could not be written, which only affects statistics.
    Flight { flight_key: Option<String> },
}

struct SlotLeaseInner {
    memorydb: Arc<dyn MemoryDB>,
    locals: Arc<Locals>,
    upstream_id: HyUuid,
    kind: LeaseKind,
}

impl SlotLease {
    fn new(
        memorydb: Arc<dyn MemoryDB>,
        locals: Arc<Locals>,
        upstream_id: HyUuid,
        acquired: store::Acquired,
    ) -> Self {
        Self {
            inner: Some(SlotLeaseInner {
                memorydb,
                locals,
                upstream_id,
                kind: LeaseKind::Slot {
                    slot_key: acquired.slot_key,
                    lease_key: acquired.lease_key,
                },
            }),
        }
    }

    fn unlimited(
        memorydb: Arc<dyn MemoryDB>,
        locals: Arc<Locals>,
        upstream_id: HyUuid,
        flight_key: Option<String>,
    ) -> Self {
        Self {
            inner: Some(SlotLeaseInner {
                memorydb,
                locals,
                upstream_id,
                kind: LeaseKind::Flight { flight_key },
            }),
        }
    }
}

#[cfg(test)]
impl SlotLease {
    /// Slot index held by this lease.
    fn slot_index(&self) -> usize {
        let inner = self.inner.as_ref().expect("lease is present");
        let LeaseKind::Slot { slot_key, .. } = &inner.kind else {
            panic!("lease does not hold a slot");
        };
        slot_key
            .rsplit(':')
            .next()
            .expect("slot key has an index")
            .parse()
            .expect("slot key index is a number")
    }

    /// Slot and lease keys of this acquisition.
    fn keys(&self) -> (&str, &str) {
        let inner = self.inner.as_ref().expect("lease is present");
        let LeaseKind::Slot {
            slot_key,
            lease_key,
        } = &inner.kind
        else {
            panic!("lease does not hold a slot");
        };
        (slot_key, lease_key)
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        let SlotLeaseInner {
            memorydb,
            locals,
            upstream_id,
            kind,
        } = inner;
        match kind {
            LeaseKind::Slot {
                slot_key,
                lease_key,
            } => {
                spawn_best_effort(async move {
                    let released =
                        store::release(&memorydb, upstream_id, &slot_key, &lease_key).await;
                    if released {
                        locals.notify(upstream_id);
                    }
                });
            }
            LeaseKind::Flight {
                flight_key: Some(flight_key),
            } => {
                spawn_best_effort(async move {
                    if let Err(err) = store::release_flight(&memorydb, &flight_key).await {
                        warn!(
                            upstream = %upstream_id,
                            error = %err,
                            "failed to release scheduler occupancy"
                        );
                    }
                });
            }
            LeaseKind::Flight { flight_key: None } => {}
        }
    }
}

/// Scheduler shared by every gateway request of this process.
pub struct Scheduler {
    memorydb: Arc<dyn MemoryDB>,
    locals: Arc<Locals>,
    timings: Timings,
}

impl Scheduler {
    pub(crate) fn new(memorydb: Arc<dyn MemoryDB>) -> Self {
        Self {
            memorydb,
            locals: Arc::new(Locals::default()),
            timings: Timings::default(),
        }
    }

    /// Current occupied slots and waiting attempts per upstream.
    pub(crate) async fn stats(&self) -> Result<HashMap<HyUuid, SchedulerLoad>, SchedulerError> {
        Ok(store::scan_stats(&self.memorydb).await?)
    }

    /// Start the background repair task. It only visits upstreams with local
    /// waiters and repairs slots that lost their TTL between `incr` and
    /// `expire`.
    pub(crate) fn start(&self) {
        let memorydb = self.memorydb.clone();
        let locals = self.locals.clone();
        let interval = self.timings.repair;
        spawn_best_effort(async move {
            loop {
                tokio::time::sleep(interval).await;
                for upstream_id in locals.upstreams() {
                    if let Err(err) = store::repair_slots(&memorydb, upstream_id).await {
                        warn!(
                            upstream = %upstream_id,
                            error = %err,
                            "failed to repair scheduler slots"
                        );
                    }
                }
            }
        });
    }

    /// Wait for a slot of the requested upstream. Unlimited upstreams never
    /// queue; their attempts only record an occupancy marker for statistics.
    /// A storage failure rejects a limited request.
    pub(crate) async fn wait(
        &self,
        request: ScheduleRequest,
    ) -> Result<Option<SlotLease>, SchedulerError> {
        let upstream_id = request.upstream_id;
        let Some(layout) = store::SlotLayout::new(request.max_concurrency) else {
            return Ok(Some(self.track_unlimited(upstream_id, request.lease).await));
        };
        let priority = request.priority;

        // The state counter allocates the FIFO sequence and publishes changes;
        // a separate bump is issued after the waiter key below is written.
        let seq = self.memorydb.incr(&store::state_key(upstream_id)).await?;
        let waiter_id = HyUuid::new().to_string();
        let wait_key = store::wait_key(upstream_id, seq, priority, &waiter_id);
        let local = self.locals.register(upstream_id);
        let _registration = LocalRegistration {
            locals: self.locals.clone(),
            upstream_id,
        };
        let mut guard = WaitGuard {
            memorydb: self.memorydb.clone(),
            locals: self.locals.clone(),
            upstream_id,
            key: wait_key.clone(),
            armed: true,
        };
        self.memorydb
            .set_ex(&wait_key, "1", &self.timings.wait_ttl)
            .await?;
        self.publish(upstream_id, &local).await;

        let mut last_heartbeat = Instant::now();
        loop {
            // Enable the notification future before looking at the state so a
            // local wake-up cannot be lost between the check and the wait.
            let notified = local.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if last_heartbeat.elapsed() >= self.timings.heartbeat {
                match self
                    .memorydb
                    .get_ex(&wait_key, &self.timings.wait_ttl)
                    .await?
                {
                    Some(_) => {}
                    None => {
                        self.memorydb
                            .set_ex(&wait_key, "1", &self.timings.wait_ttl)
                            .await?;
                        self.publish(upstream_id, &local).await;
                    }
                }
                last_heartbeat = Instant::now();
            }

            let ver = self.read_ver(upstream_id).await?;
            let acquired = {
                let mut cache = local.schedule.lock().await;
                let snapshot = self.snapshot(&mut cache, upstream_id, ver).await?;
                let selection = if snapshot.contains(&wait_key) {
                    snapshot.selection(layout)
                } else {
                    // A concurrent scan may miss a just-written key; keep this
                    // waiter visible to itself.
                    Arc::new(store::selection_with_self(
                        layout,
                        &snapshot,
                        store::Waiter {
                            key: wait_key.clone(),
                            seq,
                            priority,
                        },
                    ))
                };
                if let Some((kind, target)) = selection.target(&wait_key) {
                    let mut candidates = vec![target];
                    candidates.extend(
                        store::free_indices(layout, &snapshot.active, kind, 8)
                            .into_iter()
                            .filter(|index| *index != target),
                    );
                    store::acquire(
                        &self.memorydb,
                        upstream_id,
                        &candidates,
                        priority,
                        request.lease,
                    )
                    .await?
                } else {
                    None
                }
            };

            if let Some(acquired) = acquired {
                debug!(
                    upstream = %upstream_id,
                    index = acquired.index,
                    "gateway request awoken by scheduler"
                );
                // Build the guard before any further await so cancellation
                // during the log/state bookkeeping releases the slot.
                let lease = SlotLease::new(
                    self.memorydb.clone(),
                    self.locals.clone(),
                    upstream_id,
                    acquired,
                );
                if let Err(err) = self.memorydb.del(&wait_key).await {
                    warn!(
                        upstream = %upstream_id,
                        error = %err,
                        "failed to remove scheduler waiter key"
                    );
                }
                guard.disarm();
                self.publish(upstream_id, &local).await;
                return Ok(Some(lease));
            }

            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep(self.timings.poll) => {}
            }
        }
    }

    /// Record one in-flight attempt of an unlimited upstream.
    ///
    /// The marker only feeds statistics and metrics, so a storage failure
    /// degrades to an untracked request instead of rejecting it.
    async fn track_unlimited(&self, upstream_id: HyUuid, lease: Duration) -> SlotLease {
        let flight_key = match store::acquire_flight(&self.memorydb, upstream_id, lease).await {
            Ok(key) => Some(key),
            Err(err) => {
                warn!(
                    upstream = %upstream_id,
                    error = %err,
                    "failed to record unlimited upstream occupancy"
                );
                None
            }
        };
        SlotLease::unlimited(
            self.memorydb.clone(),
            self.locals.clone(),
            upstream_id,
            flight_key,
        )
    }

    /// Read the current state version.
    async fn read_ver(&self, upstream_id: HyUuid) -> Result<i64, SchedulerError> {
        Ok(self
            .memorydb
            .get(&store::state_key(upstream_id))
            .await?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0))
    }

    /// Return a shared snapshot, refreshing it when it is too old.
    async fn snapshot(
        &self,
        cache: &mut Option<Arc<store::Snapshot>>,
        upstream_id: HyUuid,
        ver: i64,
    ) -> Result<Arc<store::Snapshot>, SchedulerError> {
        let need_scan = match cache.as_ref() {
            None => true,
            Some(snapshot) => {
                let age = snapshot.fetched_at.elapsed();
                if snapshot.ver < ver {
                    age >= self.timings.min_refresh
                } else {
                    age >= self.timings.fallback_refresh
                }
            }
        };
        if need_scan {
            let snapshot = Arc::new(store::scan(&self.memorydb, upstream_id, ver).await?);
            *cache = Some(snapshot.clone());
            Ok(snapshot)
        } else {
            Ok(cache
                .as_ref()
                .expect("scheduler snapshot is present")
                .clone())
        }
    }

    /// Publish a state change and wake local waiters.
    async fn publish(&self, upstream_id: HyUuid, local: &LocalUpstream) {
        if let Err(err) = self.memorydb.incr(&store::state_key(upstream_id)).await {
            warn!(
                upstream = %upstream_id,
                error = %err,
                "failed to bump scheduler state"
            );
        }
        local.notify.notify_waiters();
    }
}

/// Run `future` in the current runtime, or drop it when there is none; the slot
/// lease TTL is the fallback when cleanup cannot be scheduled.
fn spawn_best_effort<F>(future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        warn!("scheduler cleanup skipped: no tokio runtime");
        return;
    };
    drop(handle.spawn(future));
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use actix_cloud::{
        memorydb::{MemoryDB, default::DefaultBackend},
        tokio,
    };
    use actix_cloud_extra::HyUuid;

    use super::{
        Locals, ScheduleRequest, Scheduler, SchedulerError, SchedulerLoad, SlotLease, Timings,
        store,
    };

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    fn timings() -> Timings {
        Timings {
            poll: Duration::from_millis(2),
            fallback_refresh: Duration::from_millis(20),
            min_refresh: Duration::from_millis(1),
            wait_ttl: Duration::from_secs(5),
            heartbeat: Duration::from_millis(20),
            repair: Duration::from_millis(20),
        }
    }

    fn scheduler(memorydb: Arc<dyn MemoryDB>) -> Arc<Scheduler> {
        Arc::new(Scheduler {
            memorydb,
            locals: Arc::new(Locals::default()),
            timings: timings(),
        })
    }

    fn request(
        upstream_id: HyUuid,
        priority: i32,
        max_concurrency: i32,
        lease: Duration,
    ) -> ScheduleRequest {
        ScheduleRequest::new(priority, upstream_id, max_concurrency, lease)
    }

    fn spawn_wait(
        scheduler: &Arc<Scheduler>,
        request: ScheduleRequest,
    ) -> tokio::task::JoinHandle<Result<Option<SlotLease>, SchedulerError>> {
        let scheduler = scheduler.clone();
        tokio::spawn(async move { scheduler.wait(request).await })
    }

    async fn wait_for_waiters(memorydb: &Arc<dyn MemoryDB>, upstream_id: HyUuid, count: usize) {
        let pattern = format!("scheduler:{upstream_id}:q:*");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let keys = memorydb.keys(&pattern).await.unwrap();
                if keys.len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("waiters did not register");
    }

    fn lease_of(
        result: Result<Result<Option<SlotLease>, SchedulerError>, tokio::task::JoinError>,
    ) -> SlotLease {
        result
            .expect("waiter task panicked")
            .expect("scheduler error")
            .expect("waiter was not granted a slot")
    }

    #[test]
    fn saturation_requires_an_occupied_limit() {
        let load = SchedulerLoad {
            upstream_id: HyUuid::new(),
            in_flight: 2,
            queued: 0,
        };
        assert!(load.saturated(2));
        assert!(!load.saturated(3));
        assert!(!load.saturated(0));
    }

    #[actix_cloud::tokio::test]
    async fn unlimited_concurrency_skips_queueing_but_tracks_in_flight() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let lease = scheduler
            .wait(request(upstream_id, 0, 0, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("unlimited lease");

        for kind in ["q", "slot", "lease"] {
            assert!(
                memorydb
                    .keys(&format!("scheduler:{upstream_id}:{kind}:*"))
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        let loads = scheduler.stats().await.unwrap();
        let load = loads.get(&upstream_id).expect("unlimited upstream load");
        assert_eq!((load.in_flight, load.queued), (1, 0));

        drop(lease);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let loads = scheduler.stats().await.unwrap();
                if loads
                    .get(&upstream_id)
                    .is_none_or(|load| load.in_flight == 0)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("unlimited occupancy was not released");
    }

    #[actix_cloud::tokio::test]
    async fn single_slot_serializes_and_wakes_the_next_waiter() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb);
        let upstream_id = HyUuid::new();

        let first = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("first lease");
        assert_eq!(first.slot_index(), 0);

        let second = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 1, Duration::from_secs(5)),
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!second.is_finished());

        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("second waiter timed out");
        let second = lease_of(second);
        assert_eq!(second.slot_index(), 0);
        drop(second);
    }

    #[actix_cloud::tokio::test]
    async fn priority_order_is_respected() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let holder = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("holder lease");

        let low = spawn_wait(
            &scheduler,
            request(upstream_id, 5, 1, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 1).await;
        let high = spawn_wait(
            &scheduler,
            request(upstream_id, 1, 1, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 2).await;

        drop(holder);
        let high_lease = tokio::time::timeout(Duration::from_secs(2), high)
            .await
            .expect("high-priority waiter timed out");
        let high_lease = lease_of(high_lease);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!low.is_finished());

        drop(high_lease);
        let low_lease = tokio::time::timeout(Duration::from_secs(2), low)
            .await
            .expect("low-priority waiter timed out");
        drop(lease_of(low_lease));
    }

    #[actix_cloud::tokio::test]
    async fn fifo_within_the_same_priority() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let holder = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("holder lease");

        let first = spawn_wait(
            &scheduler,
            request(upstream_id, 1, 1, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 1).await;
        let second = spawn_wait(
            &scheduler,
            request(upstream_id, 1, 1, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 2).await;

        drop(holder);
        let first_lease = tokio::time::timeout(Duration::from_secs(2), first)
            .await
            .expect("first waiter timed out");
        let first_lease = lease_of(first_lease);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!second.is_finished());

        drop(first_lease);
        let second_lease = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("second waiter timed out");
        drop(lease_of(second_lease));
    }

    #[actix_cloud::tokio::test]
    async fn shared_slot_prefers_lower_priority() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let reserved_a = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("first reserved lease");
        let reserved_b = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("second reserved lease");
        let shared = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("shared lease");
        assert_eq!(
            [
                reserved_a.slot_index(),
                reserved_b.slot_index(),
                shared.slot_index()
            ],
            [0, 1, 2]
        );

        let same_priority = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 3, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 1).await;
        let lower = spawn_wait(
            &scheduler,
            request(upstream_id, 5, 3, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 2).await;

        drop(shared);
        let lower_lease = tokio::time::timeout(Duration::from_secs(2), lower)
            .await
            .expect("lower-priority waiter timed out");
        let lower_lease = lease_of(lower_lease);
        assert_eq!(lower_lease.slot_index(), 2);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!same_priority.is_finished());

        drop(reserved_a);
        let same_lease = tokio::time::timeout(Duration::from_secs(2), same_priority)
            .await
            .expect("same-priority waiter timed out");
        let same_lease = lease_of(same_lease);
        assert_eq!(same_lease.slot_index(), 0);

        drop(same_lease);
        drop(lower_lease);
        drop(reserved_b);
    }

    #[actix_cloud::tokio::test]
    async fn shared_slot_falls_back_to_same_priority() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let reserved_a = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("first reserved lease");
        let reserved_b = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("second reserved lease");
        let shared = scheduler
            .wait(request(upstream_id, 0, 3, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("shared lease");

        let same_priority = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 3, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 1).await;

        drop(shared);
        let same_lease = tokio::time::timeout(Duration::from_secs(2), same_priority)
            .await
            .expect("same-priority waiter timed out");
        let same_lease = lease_of(same_lease);
        assert_eq!(same_lease.slot_index(), 2);

        drop(same_lease);
        drop(reserved_a);
        drop(reserved_b);
    }

    #[actix_cloud::tokio::test]
    async fn slot_auto_unlocks_after_the_lease() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb);
        let upstream_id = HyUuid::new();

        let holder = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_millis(150)))
            .await
            .unwrap()
            .expect("holder lease");
        assert_eq!(holder.slot_index(), 0);
        // Simulate a holder that never releases its lease.
        std::mem::forget(holder);

        let waiter = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 1, Duration::from_secs(5)),
        );
        let waiter = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("slot did not auto-unlock");
        drop(lease_of(waiter));
    }

    #[actix_cloud::tokio::test]
    async fn cancelled_waiter_is_removed() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let holder = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("holder lease");

        let waiter = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 1, Duration::from_secs(5)),
        );
        wait_for_waiters(&memorydb, upstream_id, 1).await;
        waiter.abort();
        let _ = waiter.await;

        let pattern = format!("scheduler:{upstream_id}:q:*");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if memorydb.keys(&pattern).await.unwrap().is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cancelled waiter key was not removed");

        drop(holder);
        let next = spawn_wait(
            &scheduler,
            request(upstream_id, 0, 1, Duration::from_secs(5)),
        );
        let next = tokio::time::timeout(Duration::from_secs(2), next)
            .await
            .expect("next waiter timed out");
        drop(lease_of(next));
    }

    #[actix_cloud::tokio::test]
    async fn stats_counts_slots_and_waiters() {
        let memorydb = memory();
        let upstream_id = HyUuid::new();
        let other_id = HyUuid::new();
        memorydb
            .set(&store::slot_key(upstream_id, 0), "1")
            .await
            .unwrap();
        memorydb
            .set(&store::slot_key(upstream_id, 1), "1")
            .await
            .unwrap();
        memorydb
            .set(&store::wait_key(upstream_id, 1, 0, "a"), "1")
            .await
            .unwrap();
        memorydb
            .set(&store::wait_key(other_id, 2, 0, "b"), "1")
            .await
            .unwrap();
        memorydb
            .set(&store::state_key(upstream_id), "0")
            .await
            .unwrap();

        let loads = scheduler(memorydb).stats().await.unwrap();
        assert_eq!(loads.len(), 2);
        let load = loads.get(&upstream_id).expect("upstream load");
        assert_eq!((load.in_flight, load.queued), (2, 1));
        let load = loads.get(&other_id).expect("other upstream load");
        assert_eq!((load.in_flight, load.queued), (0, 1));
    }

    #[actix_cloud::tokio::test]
    async fn storage_failure_rejects_the_request() {
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new().max_bytes(Some(1)));
        let scheduler = scheduler(memorydb);
        let upstream_id = HyUuid::new();

        let err = match scheduler
            .wait(request(upstream_id, 1, 1, Duration::from_secs(5)))
            .await
        {
            Ok(_) => panic!("scheduler should reject a storage failure"),
            Err(err) => err,
        };
        assert!(matches!(err, SchedulerError::Storage(_)));
    }

    #[actix_cloud::tokio::test]
    async fn unlimited_tracking_failure_does_not_reject_the_request() {
        let memorydb: Arc<dyn MemoryDB> = Arc::new(DefaultBackend::new().max_bytes(Some(1)));
        let scheduler = scheduler(memorydb);
        let upstream_id = HyUuid::new();

        let lease = scheduler
            .wait(request(upstream_id, 0, 0, Duration::from_secs(5)))
            .await
            .expect("unlimited requests proceed without tracking");
        assert!(lease.is_some());
    }

    #[actix_cloud::tokio::test]
    async fn release_wakes_a_waiter_on_another_instance() {
        let memorydb = memory();
        let a = scheduler(memorydb.clone());
        let b = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let holder = a
            .wait(request(upstream_id, 0, 1, Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("holder lease");
        let waiter = spawn_wait(&b, request(upstream_id, 0, 1, Duration::from_secs(5)));
        wait_for_waiters(&memorydb, upstream_id, 1).await;

        drop(holder);
        let waiter = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("cross-instance wake timed out");
        drop(lease_of(waiter));
    }

    #[actix_cloud::tokio::test]
    async fn two_schedulers_share_the_capacity() {
        let memorydb = memory();
        let a = scheduler(memorydb.clone());
        let b = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let mut tasks = Vec::new();
        for index in 0..6 {
            let scheduler = if index % 2 == 0 { &a } else { &b }.clone();
            let active = active.clone();
            let max_seen = max_seen.clone();
            let request = request(upstream_id, index % 2, 2, Duration::from_secs(5));
            tasks.push(tokio::spawn(async move {
                let lease = scheduler
                    .wait(request)
                    .await
                    .unwrap()
                    .expect("waiter was not granted a slot");
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_seen.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                drop(lease);
            }));
        }
        for task in tasks {
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .expect("waiter timed out")
                .expect("waiter task panicked");
        }

        let max_seen = max_seen.load(Ordering::SeqCst);
        assert!(max_seen <= 2, "concurrency limit exceeded: {max_seen}");
    }

    #[actix_cloud::tokio::test]
    async fn late_release_does_not_free_a_reacquired_slot() {
        let memorydb = memory();
        let scheduler = scheduler(memorydb.clone());
        let upstream_id = HyUuid::new();

        let first = scheduler
            .wait(request(upstream_id, 0, 1, Duration::from_millis(150)))
            .await
            .unwrap()
            .expect("first lease");
        let slot_key = first.keys().0.to_owned();
        let lease_key = first.keys().1.to_owned();
        std::mem::forget(first);

        let second = tokio::time::timeout(
            Duration::from_secs(2),
            scheduler.wait(request(upstream_id, 0, 1, Duration::from_secs(5))),
        )
        .await
        .expect("slot did not auto-unlock")
        .unwrap()
        .expect("second lease");
        assert_eq!(second.slot_index(), 0);

        let released = store::release(&memorydb, upstream_id, &slot_key, &lease_key).await;
        assert!(!released);
        assert!(memorydb.get(&slot_key).await.unwrap().is_some());
        drop(second);
    }

    #[actix_cloud::tokio::test]
    async fn repair_slots_sets_a_missing_ttl() {
        let memorydb = memory();
        let upstream_id = HyUuid::new();
        let slot_key = store::slot_key(upstream_id, 0);
        memorydb.set(&slot_key, "1").await.unwrap();
        assert!(memorydb.ttl(&slot_key).await.unwrap().is_none());

        assert!(store::repair_slots(&memorydb, upstream_id).await.unwrap());
        assert!(memorydb.ttl(&slot_key).await.unwrap().is_some());
        assert!(!store::repair_slots(&memorydb, upstream_id).await.unwrap());
    }
}
