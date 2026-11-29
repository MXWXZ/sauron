//! Scheduler state stored in the shared memory database.
//!
//! Keys live under `scheduler:<upstream id>`: `state` is the arrival sequence
//! and state version, `q:<seq>:<priority>:<id>` is a waiting attempt,
//! `slot:<index>` is a slot semaphore (`incr == 1` acquires),
//! `lease:<index>:<priority>:<id>` marks a slot owner, and `flight:<id>` is the
//! occupancy marker of an unlimited upstream. Cross-instance ordering is best
//! effort because MemoryDB has no compare-and-set; see the parent module for
//! the algorithm.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use actix_cloud::{
    memorydb::{MemoryDB, MemoryDBError},
    tracing::warn,
};
use actix_cloud_extra::HyUuid;

use super::SchedulerLoad;

/// A waiting attempt discovered by a snapshot scan.
#[derive(Clone, Debug)]
pub(super) struct Waiter {
    /// Exact MemoryDB key, used to match a waiter against the selection.
    pub key: String,
    /// Global arrival sequence; lower values arrived earlier.
    pub seq: i64,
    /// Effective priority; lower values are served first.
    pub priority: i32,
}

/// One occupied slot discovered by a snapshot scan.
#[derive(Clone, Copy, Debug)]
pub(super) struct ActiveSlot {
    pub index: usize,
    /// Priority of the lease owner, when its lease marker is still present.
    pub priority: Option<i32>,
}

/// State observed for one upstream at one state version.
pub(super) struct Snapshot {
    pub ver: i64,
    pub fetched_at: Instant,
    /// Waiting attempts sorted by `(priority, seq)`.
    pub waiting: Vec<Waiter>,
    /// Occupied slot indices.
    pub active: Vec<ActiveSlot>,
    /// Selection results cached per slot layout.
    selections: Mutex<HashMap<SlotLayout, Arc<Selection>>>,
}

impl Snapshot {
    fn new(ver: i64, waiting: Vec<Waiter>, active: Vec<ActiveSlot>) -> Self {
        Self {
            ver,
            fetched_at: Instant::now(),
            waiting,
            active,
            selections: Mutex::new(HashMap::new()),
        }
    }

    /// Whether this snapshot contains the waiting attempt with `key`.
    pub(super) fn contains(&self, key: &str) -> bool {
        self.waiting.iter().any(|waiter| waiter.key == key)
    }

    /// Selection for `layout`, cached for the lifetime of this snapshot.
    pub(super) fn selection(&self, layout: SlotLayout) -> Arc<Selection> {
        let mut selections = self
            .selections
            .lock()
            .expect("scheduler selection cache poisoned");
        if let Some(selection) = selections.get(&layout) {
            return selection.clone();
        }
        let selection = Arc::new(compute_selection(layout, &self.waiting, &self.active));
        selections.insert(layout, selection.clone());
        selection
    }
}

/// Slot partition of an upstream concurrency limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct SlotLayout {
    /// Number of priority-ordered (reserved) slots.
    pub reserved: usize,
    /// Index of the single FIFO (shared) slot, when the limit is above one.
    pub shared: Option<usize>,
}

impl SlotLayout {
    /// Layout for `max_concurrency`; `None` means unlimited.
    pub(super) fn new(max_concurrency: i32) -> Option<Self> {
        let total = usize::try_from(max_concurrency).ok().filter(|n| *n > 0)?;
        Some(if total == 1 {
            // A single slot behaves like a reserved slot: priority then FIFO.
            Self {
                reserved: 1,
                shared: None,
            }
        } else {
            Self {
                reserved: total - 1,
                shared: Some(total - 1),
            }
        })
    }

    /// Total number of slots.
    pub(super) fn total(self) -> usize {
        self.reserved + usize::from(self.shared.is_some())
    }
}

/// Which pool a waiter was selected for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotKind {
    Reserved,
    Shared,
}

/// Waiters selected in one scheduling decision, mapped to slot indices.
#[derive(Default)]
pub(super) struct Selection {
    reserved: Vec<(String, usize)>,
    shared: Option<(String, usize)>,
}

impl Selection {
    /// The pool and slot index `key` was selected for, or `None`.
    pub(super) fn target(&self, key: &str) -> Option<(SlotKind, usize)> {
        if let Some((_, index)) = self.reserved.iter().find(|(winner, _)| winner == key) {
            return Some((SlotKind::Reserved, *index));
        }
        self.shared
            .as_ref()
            .filter(|(winner, _)| winner == key)
            .map(|(_, index)| (SlotKind::Shared, *index))
    }
}

/// Select the winners of one scheduling decision.
///
/// `N-1` reserved slots are filled from the waiting list in `(priority, seq)`
/// order. The remaining shared slot is filled FIFO by waiting attempts whose
/// priority is below the boundary of the reserved allocation (the lowest
/// priority currently holding or receiving a reserved slot), so lower-priority
/// requests cannot be starved by leftover same-priority requests. Only when no
/// lower-priority waiter exists is the shared slot given to the earliest
/// remaining waiter.
pub(super) fn compute_selection(
    layout: SlotLayout,
    waiting: &[Waiter],
    active: &[ActiveSlot],
) -> Selection {
    let active_reserved = active
        .iter()
        .filter(|slot| slot.index < layout.reserved)
        .count();
    let active_shared = layout
        .shared
        .is_some_and(|index| active.iter().any(|slot| slot.index == index));
    let free_total = layout.total().saturating_sub(active.len());
    let free_reserved = free_total.min(layout.reserved.saturating_sub(active_reserved));
    let free_shared = if layout.shared.is_some() && !active_shared {
        free_total.saturating_sub(free_reserved).min(1)
    } else {
        0
    };

    // Only as many free indices as there are waiters can be granted.
    let free_reserved = free_indices(
        layout,
        active,
        SlotKind::Reserved,
        free_reserved.min(waiting.len()),
    );
    let reserved_count = free_reserved.len();
    let reserved_winners = &waiting[..reserved_count];
    let boundary = active
        .iter()
        .filter(|slot| slot.index < layout.reserved)
        .filter_map(|slot| slot.priority)
        .chain(reserved_winners.iter().map(|waiter| waiter.priority))
        .max();

    let mut reserved = Vec::with_capacity(reserved_count);
    for (waiter, index) in reserved_winners.iter().zip(&free_reserved) {
        reserved.push((waiter.key.clone(), *index));
    }

    let shared = if free_shared > 0 {
        let remaining = &waiting[reserved_count..];
        let winner = match boundary {
            Some(boundary) => remaining
                .iter()
                .filter(|waiter| waiter.priority > boundary)
                .min_by_key(|waiter| waiter.seq)
                .or_else(|| remaining.iter().min_by_key(|waiter| waiter.seq)),
            None => remaining.iter().min_by_key(|waiter| waiter.seq),
        };
        winner
            .zip(layout.shared)
            .map(|(waiter, index)| (waiter.key.clone(), index))
    } else {
        None
    };

    Selection { reserved, shared }
}

/// Selection for a snapshot that does not contain `this` yet.
///
/// A key scan may miss a waiter added concurrently; the waiter itself must
/// still be able to see and elect itself.
pub(super) fn selection_with_self(
    layout: SlotLayout,
    snapshot: &Snapshot,
    this: Waiter,
) -> Selection {
    let mut waiting = snapshot.waiting.clone();
    waiting.push(this);
    waiting.sort_by_key(|waiter| (waiter.priority, waiter.seq));
    compute_selection(layout, &waiting, &snapshot.active)
}

/// A slot acquired by [`acquire`].
pub(super) struct Acquired {
    pub index: usize,
    pub slot_key: String,
    pub lease_key: String,
}

/// Free slot indices of `kind`, in ascending order.
pub(super) fn free_indices(
    layout: SlotLayout,
    active: &[ActiveSlot],
    kind: SlotKind,
    limit: usize,
) -> Vec<usize> {
    let occupied: HashSet<usize> = active.iter().map(|slot| slot.index).collect();
    match kind {
        SlotKind::Reserved => (0..layout.reserved)
            .filter(|index| !occupied.contains(index))
            .take(limit)
            .collect(),
        SlotKind::Shared => layout
            .shared
            .filter(|index| !occupied.contains(index))
            .into_iter()
            .collect(),
    }
}

/// Try to acquire one of `candidates` in order.
///
/// A failed contend does not decrement the slot counter: the owner releases it
/// by deleting the key or the lease TTL expires it, so an `incr` result other
/// than `1` is simply a failed attempt.
pub(super) async fn acquire(
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    candidates: &[usize],
    priority: i32,
    lease: Duration,
) -> Result<Option<Acquired>, MemoryDBError> {
    let lease_ttl = lease_key_ttl(lease);
    for &index in candidates {
        let slot_key = slot_key(upstream_id, index);
        if memorydb.incr(&slot_key).await? != 1 {
            continue;
        }
        // From here on we own the slot key. A cancellation or storage error at
        // any await in this block must not leave it behind without a TTL.
        let mut cleanup = AcquireCleanup {
            memorydb: memorydb.clone(),
            upstream_id,
            slot_key: slot_key.clone(),
            lease_key: String::new(),
            armed: true,
        };
        let lease_key = lease_key(upstream_id, index, priority, &HyUuid::new().to_string());
        cleanup.lease_key.clone_from(&lease_key);
        // Set the lease marker before the slot TTL: its TTL starts first and is
        // shorter, so the marker can never outlive the slot it protects.
        memorydb.set_ex(&lease_key, "1", &lease_ttl).await?;
        match memorydb.expire(&slot_key, &lease).await {
            Ok(true) => {
                cleanup.disarm();
                return Ok(Some(Acquired {
                    index,
                    slot_key,
                    lease_key,
                }));
            }
            Ok(false) => {
                // The slot key vanished after our increment; it may already
                // belong to someone else, so do not delete it.
                cleanup.disarm();
                let _ = memorydb.get_del(&lease_key).await;
                let _ = memorydb.incr(&state_key(upstream_id)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

/// Best-effort cleanup of a partially acquired slot.
struct AcquireCleanup {
    memorydb: Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    slot_key: String,
    lease_key: String,
    armed: bool,
}

impl AcquireCleanup {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for AcquireCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let memorydb = self.memorydb.clone();
        let upstream_id = self.upstream_id;
        let slot_key = self.slot_key.clone();
        let lease_key = self.lease_key.clone();
        let Ok(handle) = actix_cloud::tokio::runtime::Handle::try_current() else {
            warn!(
                upstream = %upstream_id,
                "scheduler acquire cleanup skipped: no tokio runtime"
            );
            return;
        };
        drop(handle.spawn(async move {
            if !lease_key.is_empty() {
                let _ = memorydb.get_del(&lease_key).await;
            }
            if let Err(err) = memorydb.del(&slot_key).await {
                warn!(
                    upstream = %upstream_id,
                    error = %err,
                    "failed to clean up scheduler slot"
                );
            }
            let _ = memorydb.incr(&state_key(upstream_id)).await;
        }));
    }
}

/// Release a lease acquired by [`acquire`].
///
/// The lease key is unique to one acquisition and expires before its slot, so
/// a late release after the slot auto-unlocked cannot free a slot that has
/// already been re-acquired. Returns whether a slot was actually deleted.
pub(super) async fn release(
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    slot_key: &str,
    lease_key: &str,
) -> bool {
    match memorydb.get_del(lease_key).await {
        Ok(Some(_)) => {
            if let Err(err) = memorydb.del(slot_key).await {
                warn!(error = %err, "failed to release scheduler slot");
            }
            if let Err(err) = memorydb.incr(&state_key(upstream_id)).await {
                warn!(
                    upstream = %upstream_id,
                    error = %err,
                    "failed to bump scheduler state"
                );
            }
            true
        }
        Ok(None) => false,
        Err(err) => {
            warn!(
                upstream = %upstream_id,
                error = %err,
                "failed to release scheduler lease"
            );
            false
        }
    }
}

/// Record one in-flight attempt of an unlimited upstream.
///
/// Unlimited upstreams never queue, so the marker is only an occupancy key for
/// statistics; its TTL releases it when the owner crashes before its lease.
/// Each attempt gets its own key so a late release can never delete the marker
/// of another request.
pub(super) async fn acquire_flight(
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    lease: Duration,
) -> Result<String, MemoryDBError> {
    let key = flight_key(upstream_id, &HyUuid::new().to_string());
    memorydb.set_ex(&key, "1", &lease).await?;
    Ok(key)
}

/// Remove an occupancy marker acquired by [`acquire_flight`].
pub(super) async fn release_flight(
    memorydb: &Arc<dyn MemoryDB>,
    flight_key: &str,
) -> Result<(), MemoryDBError> {
    memorydb.del(flight_key).await.map(|_| ())
}

/// Give every occupied slot key a TTL when it lost one.
///
/// A process can die between acquiring a slot (`incr` creates the key without
/// a TTL) and expiring it. The owner's lease TTL is reused when available;
/// otherwise a short TTL makes sure the slot cannot stay locked forever.
pub(super) async fn repair_slots(
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
) -> Result<bool, MemoryDBError> {
    let keys = memorydb.keys(&scan_pattern(upstream_id)).await?;
    let mut slot_keys = Vec::new();
    let mut lease_keys = Vec::new();
    for key in keys {
        match parse_key(&key) {
            Some((_, ParsedKey::Slot { index })) => slot_keys.push((key, index)),
            Some((_, ParsedKey::Lease { index, .. })) => lease_keys.push((key, index)),
            _ => {}
        }
    }
    if slot_keys.is_empty() {
        return Ok(false);
    }

    let mut lease_ttls: HashMap<usize, Duration> = HashMap::new();
    for (key, index) in lease_keys {
        if let Ok(Some(ttl)) = memorydb.ttl(&key).await {
            lease_ttls.insert(index, ttl);
        }
    }

    let mut repaired = false;
    for (key, index) in slot_keys {
        if memorydb.ttl(&key).await?.is_none() {
            let ttl = lease_ttls
                .get(&index)
                .copied()
                .unwrap_or(Duration::from_secs(1));
            if memorydb.expire(&key, &ttl).await? {
                repaired = true;
            }
        }
    }
    if repaired && let Err(err) = memorydb.incr(&state_key(upstream_id)).await {
        warn!(
            upstream = %upstream_id,
            error = %err,
            "failed to bump scheduler state"
        );
    }
    Ok(repaired)
}

/// Count in-flight attempts and waiting attempts per upstream.
///
/// In-flight attempts are occupied slots of limited upstreams plus the
/// occupancy markers of unlimited ones.
pub(super) async fn scan_stats(
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<HashMap<HyUuid, SchedulerLoad>, MemoryDBError> {
    let keys = memorydb.keys(ALL_KEYS_PATTERN).await?;
    let mut loads: HashMap<HyUuid, SchedulerLoad> = HashMap::new();
    for key in keys {
        let Some((upstream_id, parsed)) = parse_key(&key) else {
            continue;
        };
        let load = loads.entry(upstream_id).or_insert(SchedulerLoad {
            upstream_id,
            in_flight: 0,
            queued: 0,
        });
        match parsed {
            ParsedKey::Slot { .. } | ParsedKey::Flight => {
                load.in_flight = load.in_flight.saturating_add(1);
            }
            ParsedKey::Wait { .. } => load.queued = load.queued.saturating_add(1),
            _ => {}
        }
    }
    Ok(loads)
}

/// Scan the scheduler state of `upstream_id`.
pub(super) async fn scan(
    memorydb: &Arc<dyn MemoryDB>,
    upstream_id: HyUuid,
    ver: i64,
) -> Result<Snapshot, MemoryDBError> {
    let keys = memorydb.keys(&scan_pattern(upstream_id)).await?;

    let mut waiting = Vec::new();
    let mut active = Vec::new();
    let mut seen = HashSet::new();
    let mut lease_priorities: HashMap<usize, i32> = HashMap::new();
    for key in keys {
        match parse_key(&key) {
            Some((_, ParsedKey::Wait { seq, priority })) => {
                waiting.push(Waiter { key, seq, priority });
            }
            Some((_, ParsedKey::Slot { index })) => {
                if seen.insert(index) {
                    active.push(ActiveSlot {
                        index,
                        priority: None,
                    });
                }
            }
            Some((_, ParsedKey::Lease { index, priority })) => {
                lease_priorities
                    .entry(index)
                    .and_modify(|known| *known = (*known).max(priority))
                    .or_insert(priority);
            }
            Some((_, ParsedKey::State))
            | Some((_, ParsedKey::Flight))
            | Some((_, ParsedKey::Other)) => {}
            None => warn!(key = %key, "malformed scheduler key"),
        }
    }
    waiting.sort_by_key(|waiter| (waiter.priority, waiter.seq));
    for slot in &mut active {
        slot.priority = lease_priorities.get(&slot.index).copied();
    }

    Ok(Snapshot::new(ver, waiting, active))
}

/// Key of the arrival/version counter of `upstream_id`.
pub(super) fn state_key(upstream_id: HyUuid) -> String {
    format!("scheduler:{upstream_id}:state")
}

/// Key of one waiting attempt.
pub(super) fn wait_key(upstream_id: HyUuid, seq: i64, priority: i32, id: &str) -> String {
    format!("scheduler:{upstream_id}:q:{seq}:{priority}:{id}")
}

/// Key of one slot counter.
pub(super) fn slot_key(upstream_id: HyUuid, index: usize) -> String {
    format!("scheduler:{upstream_id}:slot:{index}")
}

/// Key of one in-flight request of an unlimited upstream.
pub(super) fn flight_key(upstream_id: HyUuid, id: &str) -> String {
    format!("scheduler:{upstream_id}:flight:{id}")
}

fn lease_key(upstream_id: HyUuid, index: usize, priority: i32, id: &str) -> String {
    format!("scheduler:{upstream_id}:lease:{index}:{priority}:{id}")
}

fn scan_pattern(upstream_id: HyUuid) -> String {
    format!("scheduler:{upstream_id}:*")
}

/// Pattern matching every scheduler key, for cross-upstream reporting.
const ALL_KEYS_PATTERN: &str = "scheduler:*";

/// TTL of the lease marker: slightly shorter than the slot TTL so it can never
/// outlive the slot it protects.
fn lease_key_ttl(lease: Duration) -> Duration {
    let margin = Duration::from_millis(100).min(lease / 20);
    lease.saturating_sub(margin).max(Duration::from_millis(1))
}

/// Classified scheduler key.
enum ParsedKey {
    State,
    Wait {
        seq: i64,
        priority: i32,
    },
    Slot {
        index: usize,
    },
    Lease {
        index: usize,
        priority: i32,
    },
    /// Occupancy marker of one in-flight request of an unlimited upstream.
    Flight,
    /// A known prefix tag that this version does not understand.
    Other,
}

fn parse_key(key: &str) -> Option<(HyUuid, ParsedKey)> {
    let mut parts = key.split(':');
    if parts.next()? != "scheduler" {
        return None;
    }
    let upstream_id = HyUuid::parse(parts.next()?).ok()?;
    let parsed = match parts.next()? {
        "state" => ParsedKey::State,
        "q" => {
            let seq = parts.next()?.parse().ok()?;
            let priority = parts.next()?.parse().ok()?;
            parts.next()?;
            ParsedKey::Wait { seq, priority }
        }
        "slot" => {
            let index = parts.next()?.parse().ok()?;
            ParsedKey::Slot { index }
        }
        "lease" => {
            let index = parts.next()?.parse().ok()?;
            let priority = parts.next()?.parse().ok()?;
            parts.next()?;
            ParsedKey::Lease { index, priority }
        }
        "flight" => {
            parts.next()?;
            ParsedKey::Flight
        }
        _ => ParsedKey::Other,
    };
    Some((upstream_id, parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiter(seq: i64, priority: i32) -> Waiter {
        Waiter {
            key: format!("waiter-{seq}"),
            seq,
            priority,
        }
    }

    fn slot(index: usize, priority: Option<i32>) -> ActiveSlot {
        ActiveSlot { index, priority }
    }

    fn keys(selection: &Selection) -> (Vec<(String, usize)>, Option<(String, usize)>) {
        (selection.reserved.clone(), selection.shared.clone())
    }

    fn layout(total: i32) -> SlotLayout {
        SlotLayout::new(total).expect("layout is limited")
    }

    #[test]
    fn layouts_partition_the_limit() {
        assert_eq!(SlotLayout::new(-1), None);
        assert_eq!(SlotLayout::new(0), None);
        assert_eq!(
            SlotLayout::new(1),
            Some(SlotLayout {
                reserved: 1,
                shared: None,
            })
        );
        assert_eq!(
            SlotLayout::new(2),
            Some(SlotLayout {
                reserved: 1,
                shared: Some(1),
            })
        );
        assert_eq!(
            SlotLayout::new(4),
            Some(SlotLayout {
                reserved: 3,
                shared: Some(3),
            })
        );
        assert_eq!(layout(4).total(), 4);
        assert_eq!(layout(1).total(), 1);
    }

    #[test]
    fn single_slot_uses_priority_then_fifo() {
        // Sorted by (priority, seq): the higher-priority waiter wins.
        let waiting = vec![waiter(2, 1), waiter(1, 2)];
        let (reserved, shared) = keys(&compute_selection(layout(1), &waiting, &[]));
        assert_eq!(reserved, [("waiter-2".into(), 0)]);
        assert_eq!(shared, None);

        // Same priority: the earlier sequence wins.
        let waiting = vec![waiter(1, 1), waiter(2, 1)];
        let (reserved, _) = keys(&compute_selection(layout(1), &waiting, &[]));
        assert_eq!(reserved, [("waiter-1".into(), 0)]);
    }

    #[test]
    fn reserved_slots_fill_by_priority_and_fifo() {
        let waiting = vec![waiter(1, 1), waiter(2, 1), waiter(3, 1), waiter(4, 2)];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &[]));
        assert_eq!(reserved, [("waiter-1".into(), 0), ("waiter-2".into(), 1)]);
        // The shared slot prefers the lower-priority waiter over the
        // same-priority leftover.
        assert_eq!(shared, Some(("waiter-4".into(), 2)));
    }

    #[test]
    fn shared_slot_falls_back_to_earliest_leftover() {
        let waiting = vec![waiter(1, 1), waiter(2, 1), waiter(3, 1)];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &[]));
        assert_eq!(reserved, [("waiter-1".into(), 0), ("waiter-2".into(), 1)]);
        assert_eq!(shared, Some(("waiter-3".into(), 2)));
    }

    #[test]
    fn shared_slot_is_fifo_within_the_lower_priority_group() {
        let waiting = vec![
            waiter(1, 0),
            waiter(2, 0),
            waiter(3, 5),
            waiter(4, 3),
            waiter(5, 5),
        ];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &[]));
        assert_eq!(reserved, [("waiter-1".into(), 0), ("waiter-2".into(), 1)]);
        // All three remaining waiters are below the boundary; the earliest
        // arrival wins regardless of its exact priority.
        assert_eq!(shared, Some(("waiter-3".into(), 2)));
    }

    #[test]
    fn boundary_comes_from_active_reserved_holders() {
        // Both reserved slots are held; the boundary is the lowest priority
        // among their lease markers.
        let active = vec![slot(0, Some(1)), slot(1, Some(2))];
        let waiting = vec![waiter(1, 2), waiter(2, 3), waiter(3, 4)];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &active));
        assert!(reserved.is_empty());
        // FIFO among all waiters below priority 2: waiter 2 (p3).
        assert_eq!(shared, Some(("waiter-2".into(), 2)));
    }

    #[test]
    fn boundary_equality_is_not_lower_priority() {
        let waiting = vec![waiter(1, 0), waiter(2, 1)];
        let active = vec![slot(0, Some(0))];
        let (reserved, shared) = keys(&compute_selection(layout(2), &waiting, &active));
        assert!(reserved.is_empty());
        assert_eq!(shared, Some(("waiter-2".into(), 1)));
    }

    #[test]
    fn shared_slot_is_not_granted_when_held() {
        let active = vec![slot(0, Some(0)), slot(1, Some(0)), slot(2, Some(0))];
        let waiting = vec![waiter(1, 0), waiter(2, 5)];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &active));
        assert!(reserved.is_empty());
        assert_eq!(shared, None);
    }

    #[test]
    fn more_free_slots_than_waiters() {
        let waiting = vec![waiter(1, 1)];
        let (reserved, shared) = keys(&compute_selection(layout(4), &waiting, &[]));
        assert_eq!(reserved, [("waiter-1".into(), 0)]);
        assert_eq!(shared, None);
    }

    #[test]
    fn free_reserved_indices_skip_occupied_slots() {
        let active = vec![slot(0, Some(0))];
        let waiting = vec![waiter(1, 0), waiter(2, 0), waiter(3, 5)];
        let (reserved, shared) = keys(&compute_selection(layout(4), &waiting, &active));
        assert_eq!(reserved, [("waiter-1".into(), 1), ("waiter-2".into(), 2)]);
        assert_eq!(shared, Some(("waiter-3".into(), 3)));
    }

    #[test]
    fn stale_slot_indices_still_consume_capacity() {
        let active = vec![slot(5, Some(0))];
        let waiting = vec![waiter(1, 0), waiter(2, 0), waiter(3, 0)];
        let (reserved, shared) = keys(&compute_selection(layout(3), &waiting, &active));
        assert_eq!(reserved, [("waiter-1".into(), 0), ("waiter-2".into(), 1)]);
        // Only two of the three slots are free after the stale holder.
        assert_eq!(shared, None);
    }

    #[test]
    fn empty_waiting_list_selects_nothing() {
        let (reserved, shared) = keys(&compute_selection(layout(3), &[], &[]));
        assert!(reserved.is_empty());
        assert_eq!(shared, None);
    }

    #[test]
    fn selection_with_self_inserts_the_waiter() {
        let snapshot = Snapshot::new(1, vec![waiter(1, 0)], vec![]);
        let selection = selection_with_self(layout(1), &snapshot, waiter(2, 0));
        let (reserved, _) = keys(&selection);
        assert_eq!(reserved, [("waiter-1".into(), 0)]);
        let selection = selection_with_self(layout(1), &snapshot, waiter(0, 0));
        let (reserved, _) = keys(&selection);
        assert_eq!(reserved, [("waiter-0".into(), 0)]);
    }

    #[test]
    fn scheduler_keys_round_trip() {
        let upstream = HyUuid::new();
        let id = HyUuid::new().to_string();

        assert!(matches!(
            parse_key(&state_key(upstream)),
            Some((id, ParsedKey::State)) if id == upstream
        ));

        match parse_key(&wait_key(upstream, 42, -3, &id)) {
            Some((key_upstream, ParsedKey::Wait { seq, priority })) => {
                assert_eq!(key_upstream, upstream);
                assert_eq!((seq, priority), (42, -3));
            }
            _ => panic!("wait key did not parse"),
        }
        match parse_key(&slot_key(upstream, 7)) {
            Some((key_upstream, ParsedKey::Slot { index })) => {
                assert_eq!(key_upstream, upstream);
                assert_eq!(index, 7);
            }
            _ => panic!("slot key did not parse"),
        }
        match parse_key(&lease_key(upstream, 7, -2, &id)) {
            Some((key_upstream, ParsedKey::Lease { index, priority })) => {
                assert_eq!(key_upstream, upstream);
                assert_eq!((index, priority), (7, -2));
            }
            _ => panic!("lease key did not parse"),
        }
        assert!(matches!(
            parse_key(&format!("scheduler:{upstream}:unknown")),
            Some((_, ParsedKey::Other))
        ));
        assert!(parse_key(&format!("scheduler:{upstream}:q:bad:1:{id}")).is_none());
        assert!(parse_key(&format!("scheduler:{upstream}:slot:bad")).is_none());
        assert!(parse_key("other:key").is_none());
    }
}
