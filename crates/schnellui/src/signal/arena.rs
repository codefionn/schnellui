//! The arena: node storage, coloring flags, dependency edges, push propagation
//! and the pull/recompute pass (SOUL §3.1).

use super::*;

/// Node coloring, packed into one byte of bitflags — never several bools
/// (SOUL §3.1). `Clean`/`Check`/`Dirty` are mutually exclusive *color* states;
/// the high bits carry orthogonal status.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct NodeFlags(u8);

impl NodeFlags {
    /// value valid, nothing to do.
    pub const CLEAN: NodeFlags = NodeFlags(0b0000_0000);
    /// a *transitive* ancestor changed; must verify sources before trusting cache.
    pub const CHECK: NodeFlags = NodeFlags(0b0000_0001);
    /// a *direct* source changed; must recompute.
    pub const DIRTY: NodeFlags = NodeFlags(0b0000_0010);
    /// mask over the color bits (`CLEAN`/`CHECK`/`DIRTY`).
    pub const COLOR_MASK: NodeFlags = NodeFlags(0b0000_0011);
    /// this node subscribes to reads while its compute runs. In this runtime the
    /// flag doubles as the *effect* (sink) marker: effects carry it and are queued
    /// on push; memos track deps the same way but omit it so they stay pull-only.
    pub const TRACKING: NodeFlags = NodeFlags(0b0000_0100);
    /// A source changed on another thread while this node was `RUNNING`, so the
    /// value the run produces may be stale; the run leaves the node dirty.
    pub(crate) const STALE: NodeFlags = NodeFlags(0b0000_1000);
    /// currently executing (cycle guard).
    pub const RUNNING: NodeFlags = NodeFlags(0b0001_0000);
    /// A manual subscription has already put its key in its group's ready queue.
    /// It stays coalesced until the producer is tracked again.
    pub(crate) const NOTIFIED: NodeFlags = NodeFlags(0b0010_0000);
    /// The node sits in `pending_effects` / `pending_subscriptions`. Set on
    /// enqueue, cleared when a flush drains the queue, so enqueueing is an O(1)
    /// flag test instead of a scan of the queue.
    pub(crate) const QUEUED: NodeFlags = NodeFlags(0b0100_0000);
    /// This node owns at least one child in `Runtime::scopes`. Allows
    /// `recompute` and `Subscription::track` to skip the scope table lookup
    /// when a node creates no child nodes (the common steady-state case).
    pub(crate) const HAS_CHILDREN: NodeFlags = NodeFlags(0b1000_0000);

    /// Returns the color component (`CLEAN`/`CHECK`/`DIRTY`).
    #[inline]
    pub fn color(self) -> NodeFlags {
        NodeFlags(self.0 & Self::COLOR_MASK.0)
    }

    /// Replaces the color component, leaving status bits untouched.
    #[inline]
    pub fn set_color(&mut self, color: NodeFlags) {
        self.0 = (self.0 & !Self::COLOR_MASK.0) | (color.0 & Self::COLOR_MASK.0);
    }

    /// `true` if every bit in `flag` is set.
    #[inline]
    pub fn contains(self, flag: NodeFlags) -> bool {
        (self.0 & flag.0) == flag.0
    }

    /// Sets every bit in `flag`.
    #[inline]
    pub fn insert(&mut self, flag: NodeFlags) {
        self.0 |= flag.0;
    }

    /// Clears every bit in `flag`.
    #[inline]
    pub fn remove(&mut self, flag: NodeFlags) {
        self.0 &= !flag.0;
    }
}

/// Type-erased boxed cell; `Send + Sync` so the runtime stays `Send` (§3.1).
pub(crate) type AnyCell = Box<dyn Any + Send + Sync>;
/// Opt-in equality gate (`None` = the compute decides change) (SOUL §3.1).
pub(crate) type EqualsFn = fn(&dyn Any, &dyn Any) -> bool;
/// A memo compute: writes into the cell, returns whether it changed.
pub(crate) type ComputeFn = Box<dyn FnMut(&mut dyn Any) -> bool + Send>;
/// An effect body: sinks never produce a value or propagate changes.
pub(crate) type EffectFn = Box<dyn FnMut() + Send>;

/// One dependency edge as seen from one end. `back` is the index of the mirror
/// entry in the peer's list: for `a.sources[i] = Edge { node: b, back: j }` the
/// mirror is `b.observers[j] = Edge { node: a, back: i }`. That makes unlinking an
/// O(1) `swap_remove` plus one patched back index, never a search.
#[derive(Clone, Copy)]
pub(crate) struct Edge {
    pub(crate) node: NodeId,
    pub(crate) back: u32,
}

/// Role-specific payload of an arena node. Packing mutually exclusive fields into
/// an enum keeps `Node` compact and lets hot loops dispatch on a single tag.
pub(crate) enum NodeKind {
    Signal {
        value: Option<AnyCell>,
        equals: Option<EqualsFn>,
    },
    Memo {
        value: Option<AnyCell>,
        compute: Option<ComputeFn>,
    },
    Effect {
        compute: Option<EffectFn>,
    },
    Subscription {
        group: SubscriptionGroupId,
        key: u64,
        /// index of this subscription in its group's member list.
        group_index: u32,
        /// index of this subscription's key in its group's `ready` queue, or
        /// `NOT_READY` when it is not queued.
        ready_index: u32,
    },
    Scope,
}

/// One arena node (SOUL §3.1).
pub(crate) struct Node {
    pub(crate) flags: NodeFlags,
    /// During a run, `sources[..cursor]` were read in this run; the rest are last
    /// run's edges not yet confirmed (swept when the run ends).
    pub(crate) cursor: u32,
    /// Id of the tracking run in progress (0 when idle). Unique per run.
    pub(crate) run: u64,
    /// inline the common single-dep case (Sycamore's trick).
    pub(crate) sources: SmallVec<[Edge; 1]>,
    pub(crate) observers: SmallVec<[Edge; 2]>,
    pub(crate) kind: NodeKind,
    /// bumped only on a real value change.
    pub(crate) version: u64,
    /// owner scope, for tree disposal.
    pub(crate) owner: Option<NodeId>,
    /// Dedupe hint: the last run that linked this node as a source, and the slot
    /// it used in that observer's source list. Only an optimisation; a stale or
    /// overwritten mark costs at worst one extra, still consistent, edge.
    pub(crate) mark_observer: NodeId,
    pub(crate) mark_run: u64,
    pub(crate) mark_slot: u32,
}

impl Node {
    fn with_kind(kind: NodeKind, flags: NodeFlags) -> Node {
        Node {
            flags,
            cursor: 0,
            run: 0,
            sources: SmallVec::new(),
            observers: SmallVec::new(),
            kind,
            version: 0,
            owner: None,
            mark_observer: NodeId::default(),
            mark_run: 0,
            mark_slot: 0,
        }
    }

    pub(crate) fn signal(value: AnyCell, equals: Option<EqualsFn>) -> Node {
        Node::with_kind(
            NodeKind::Signal {
                value: Some(value),
                equals,
            },
            NodeFlags::default(),
        )
    }

    pub(crate) fn memo(value: AnyCell, compute: ComputeFn) -> Node {
        let mut flags = NodeFlags::default();
        flags.set_color(NodeFlags::DIRTY);
        Node::with_kind(
            NodeKind::Memo {
                value: Some(value),
                compute: Some(compute),
            },
            flags,
        )
    }

    pub(crate) fn effect(compute: EffectFn) -> Node {
        let mut flags = NodeFlags::default();
        flags.set_color(NodeFlags::DIRTY);
        flags.insert(NodeFlags::TRACKING);
        Node::with_kind(
            NodeKind::Effect {
                compute: Some(compute),
            },
            flags,
        )
    }

    pub(crate) fn subscription(group: SubscriptionGroupId, key: u64) -> Node {
        Node::with_kind(
            NodeKind::Subscription {
                group,
                key,
                group_index: 0,
                ready_index: NOT_READY,
            },
            NodeFlags::default(),
        )
    }

    pub(crate) fn scope() -> Node {
        Node::with_kind(NodeKind::Scope, NodeFlags::default())
    }

    #[inline]
    pub(crate) fn value_ref(&self) -> Option<&AnyCell> {
        match &self.kind {
            NodeKind::Signal { value, .. } | NodeKind::Memo { value, .. } => value.as_ref(),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn take_value(&mut self) -> Option<AnyCell> {
        match &mut self.kind {
            NodeKind::Signal { value, .. } | NodeKind::Memo { value, .. } => value.take(),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn put_value(&mut self, cell: AnyCell) {
        match &mut self.kind {
            NodeKind::Signal { value, .. } | NodeKind::Memo { value, .. } => *value = Some(cell),
            _ => {}
        }
    }
}

/// The process-global reactive arena (SOUL §3.1). Access it through the free
/// functions and handle methods; the single lock is acquired per operation and
/// **never** held across user code.
pub struct Runtime {
    pub(crate) nodes: SlotMap<NodeId, Node>,
    /// scope/effect → nodes it owns, for O(scope) disposal.
    pub(crate) scopes: SecondaryMap<NodeId, SmallVec<[NodeId; 4]>>,
    /// effects queued by the push phase, drained by [`Runtime::flush`]. Retains
    /// capacity across frames (grow-only pool) — zero alloc in steady state. A
    /// node is listed at most once (`QUEUED`); ids of nodes disposed while queued
    /// stay until the next drain and are skipped there (keys are generational).
    pub(crate) pending_effects: Vec<NodeId>,
    /// Manual subscriptions awaiting pull/settling at the next flush.
    pub(crate) pending_subscriptions: Vec<NodeId>,
    /// double-buffer for [`Runtime::flush`]: the queued effects are drained here
    /// so re-queues during the flush land in a fresh `pending_effects` without a
    /// realloc. Grow-only, cleared-and-refilled.
    pub(crate) flush_scratch: Vec<NodeId>,
    pub(crate) subscription_flush_scratch: Vec<NodeId>,
    pub(crate) subscription_groups: SlotMap<SubscriptionGroupId, SubscriptionGroupState>,
    /// pooled work stack for the push propagation walk (transitive descendants
    /// only — direct observers are handled in place). Grow-only, `mem::take`n
    /// out per call and put back — zero alloc once warm.
    pub(crate) propagate_stack: Vec<NodeId>,
    /// pooled explicit stacks for `update_if_necessary`. A pull can nest (user
    /// code reads a memo that is not settled yet), so this is a pool, not one
    /// buffer; each call takes one and returns it.
    pub(crate) pull_pool: Vec<Vec<PullFrame>>,
    /// pooled work stack for iterative tree disposal.
    pub(crate) dispose_stack: Vec<NodeId>,
    /// source of unique tracking-run ids (never 0).
    pub(crate) run_counter: u64,
    /// flushes in progress (they hold drained work outside the queues).
    pub(crate) flushers: u32,
    /// The node whose compute is currently running on each participating thread,
    /// for automatic dependency tracking (§3.3). Context remains runtime-owned
    /// rather than thread-local, but parallel producers cannot steal one another's
    /// observer while user code runs outside the arena lock.
    pub(crate) current_observers: SmallVec<[(u64, NodeId); 4]>,
    /// Ownership scope installed for each participating thread. Like observer
    /// tracking, scopes are runtime-owned but must be thread-local in effect:
    /// user code runs outside the arena lock, so one app/test must never attach
    /// newly created nodes under another thread's scope.
    pub(crate) current_scopes: SmallVec<[(u64, NodeId); 4]>,
    /// O(1) "did anything change anywhere" gate (§3.1).
    pub(crate) global_version: u64,
    /// Value cells taken out of the arena while user code reads or writes them
    /// with the lock released. See [`borrow_value`].
    pub(crate) lends: SmallVec<[Lend; 4]>,
    /// Threads parked in [`borrow_value`] until a lent cell comes back.
    pub(crate) lend_waiters: u32,
}

/// A value cell lent out of the arena: a signal or memo read through a closure,
/// a transaction, or a memo recompute.
pub(crate) struct Lend {
    pub(crate) node: NodeId,
    pub(crate) thread: u64,
    /// Set for a shared read, so a nested read on the same thread can see the
    /// value too. `None` for a write or a memo recompute.
    pub(crate) shared: Option<SharedCell>,
}

/// The address of a cell lent for a shared read. The box it points into is held
/// by the frame that borrowed it, which sits further up the same thread's stack
/// for as long as the lend is listed, so a nested read there may dereference it.
#[derive(Clone, Copy)]
pub(crate) struct SharedCell(*const (dyn Any + Send + Sync));

// SAFETY: a `SharedCell` lives in the shared runtime but is only dereferenced by
// the thread recorded next to it in its `Lend` (see `borrow_value`).
unsafe impl Send for SharedCell {}
unsafe impl Sync for SharedCell {}

impl SharedCell {
    /// The lent value.
    ///
    /// # Safety
    /// Only the thread that lent the cell may call this, while the lend is
    /// still listed.
    pub(crate) unsafe fn get<'a>(self) -> &'a (dyn Any + Send + Sync) {
        // SAFETY: upheld by the caller, see above.
        unsafe { &*self.0 }
    }
}

/// What [`borrow_value`] found.
pub(crate) enum Borrowed {
    /// The cell, now lent to the caller, which hands it back with [`return_value`].
    Lent(AnyCell),
    /// This thread already reads the value further up its stack.
    Shared(SharedCell),
    /// This thread is writing the value (or recomputing the memo) further up its
    /// stack, or asked to write while it reads it.
    Conflict,
    /// The node was disposed.
    Gone,
}

/// Wakes threads parked in [`borrow_value`] when a lent cell comes back.
static LEND_RETURNED: parking_lot::Condvar = parking_lot::Condvar::new();

/// Takes a signal's or memo's value cell out of the arena so user code can use
/// it with the lock released. A cell another thread holds is waited for; one
/// this thread holds further up its stack is shared when both uses are reads
/// and reported as [`Borrowed::Conflict`] otherwise.
pub(crate) fn borrow_value(
    rt: &mut MutexGuard<'static, Runtime>,
    id: NodeId,
    shared: bool,
) -> Borrowed {
    let thread = thread_key();
    loop {
        let Some(node) = rt.nodes.get_mut(id) else {
            return Borrowed::Gone;
        };
        if let Some(cell) = node.take_value() {
            let lent = shared.then_some(SharedCell(&*cell as *const (dyn Any + Send + Sync)));
            rt.lends.push(Lend {
                node: id,
                thread,
                shared: lent,
            });
            return Borrowed::Lent(cell);
        }
        let Some(lend) = rt.lends.iter().find(|lend| lend.node == id) else {
            // Neither in the arena nor lent out: not a value node.
            return Borrowed::Gone;
        };
        if lend.thread == thread {
            return match (lend.shared, shared) {
                (Some(cell), true) => Borrowed::Shared(cell),
                _ => Borrowed::Conflict,
            };
        }
        rt.lend_waiters += 1;
        LEND_RETURNED.wait(rt);
        rt.lend_waiters -= 1;
    }
}

/// Hands a cell from [`borrow_value`] back to the arena. Returns the cell when
/// its node was disposed meanwhile, for the caller to drop once the lock is
/// released.
#[must_use]
pub(crate) fn return_value(rt: &mut Runtime, id: NodeId, cell: AnyCell) -> Option<AnyCell> {
    end_lend(rt, id);
    match rt.nodes.get_mut(id) {
        Some(node) => {
            node.put_value(cell);
            None
        }
        None => Some(cell),
    }
}

/// Whether `id` runs on another thread than this one.
fn running_elsewhere(lends: &[Lend], id: NodeId) -> bool {
    let thread = thread_key();
    lends
        .iter()
        .any(|lend| lend.node == id && lend.thread != thread)
}

/// Schedules another run of a node whose run read a source that another
/// thread changed meanwhile: an effect is queued again, and a memo's
/// observers learn that it is dirty.
fn rerun_stale(rt: &mut Runtime, id: NodeId, propagated: bool) {
    let Some(node) = rt.nodes.get_mut(id) else {
        return;
    };
    match node.kind {
        NodeKind::Effect { .. } if !node.flags.contains(NodeFlags::QUEUED) => {
            node.flags.insert(NodeFlags::QUEUED);
            rt.pending_effects.push(id);
            update_pending_work(rt);
        }
        NodeKind::Memo { .. } if !propagated => propagate_change(rt, id),
        _ => {}
    }
}

/// Unlists this thread's lend of `id` and wakes the threads waiting for it.
pub(crate) fn end_lend(rt: &mut Runtime, id: NodeId) {
    let thread = thread_key();
    if let Some(index) = rt
        .lends
        .iter()
        .rposition(|lend| lend.node == id && lend.thread == thread)
    {
        rt.lends.swap_remove(index);
    }
    if rt.lend_waiters > 0 {
        LEND_RETURNED.notify_all();
    }
}

pub(crate) static RUNTIME: Lazy<Mutex<Runtime>> = Lazy::new(|| {
    Mutex::new(Runtime {
        nodes: SlotMap::with_key(),
        scopes: SecondaryMap::new(),
        pending_effects: Vec::new(),
        pending_subscriptions: Vec::new(),
        flush_scratch: Vec::new(),
        subscription_flush_scratch: Vec::new(),
        subscription_groups: SlotMap::with_key(),
        propagate_stack: Vec::new(),
        pull_pool: Vec::new(),
        dispose_stack: Vec::new(),
        run_counter: 0,
        flushers: 0,
        current_observers: SmallVec::new(),
        current_scopes: SmallVec::new(),
        global_version: 0,
        lends: SmallVec::new(),
        lend_waiters: 0,
    })
});

/// Serializes complete flushes without keeping the arena lock across user code.
/// A second app/thread must not observe the pending queues as empty while the
/// first flusher still owns their drained work in local scratch buffers. It is
/// reentrant so an effect may settle newly queued work on the same thread.
pub(crate) static FLUSH_LOCK: ReentrantMutex<()> = ReentrantMutex::new(());

/// Fast-path mirror of `!pending_effects.is_empty() || !pending_subscriptions.is_empty() || flushers > 0`.
/// Updated only under `RUNTIME.lock()`, so `Runtime::flush()` returns in one
/// atomic load without locking when nothing is pending.
pub(crate) static PENDING_WORK: AtomicBool = AtomicBool::new(false);

/// Lock-free mirror of `Runtime::global_version`, updated under `RUNTIME.lock()`.
pub(crate) static GLOBAL_VERSION: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(crate) fn bump_global_version(rt: &mut Runtime) {
    rt.global_version = rt.global_version.wrapping_add(1);
    GLOBAL_VERSION.store(rt.global_version, Ordering::Release);
}

#[inline]
fn update_pending_work(rt: &Runtime) {
    let any =
        !rt.pending_effects.is_empty() || !rt.pending_subscriptions.is_empty() || rt.flushers > 0;
    PENDING_WORK.store(any, Ordering::Release);
}

/// Most drain rounds one [`Runtime::flush`] runs before it assumes effects are
/// feeding each other forever. Legitimate effect chains are a handful deep.
pub(crate) const MAX_FLUSH_ROUNDS: usize = 1000;
pub(crate) static FLUSH_CYCLE_LOGGED: AtomicBool = AtomicBool::new(false);

/// Counts a flush in progress so concurrent callers cannot take the "nothing
/// queued" shortcut while another flusher still holds drained work. Normal
/// completion disarms it inside the final runtime lock to avoid an extra lock.
pub(crate) struct FlushGuard {
    active: bool,
}

impl FlushGuard {
    #[inline]
    fn entered() -> FlushGuard {
        FlushGuard { active: true }
    }

    #[inline]
    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for FlushGuard {
    fn drop(&mut self) {
        if self.active {
            let mut rt = RUNTIME.lock();
            rt.flushers -= 1;
            update_pending_work(&rt);
        }
    }
}

/// Settles every direct (`DIRTY`), `CLEAN`, `RUNNING`, or dead subscription in
/// `rt.pending_subscriptions` without releasing the lock. Returns `true` when
/// the queue is completely emptied (no `CHECK` subscriptions remain).
fn settle_direct_subscriptions(rt: &mut Runtime) -> bool {
    let mut subs = std::mem::take(&mut rt.pending_subscriptions);
    let mut remaining = 0usize;
    for i in 0..subs.len() {
        let id = subs[i];
        let action = match rt.nodes.get_mut(id) {
            Some(node) => {
                if node.flags.contains(NodeFlags::RUNNING) || node.flags.color() == NodeFlags::CLEAN
                {
                    node.flags.remove(NodeFlags::QUEUED);
                    0 // already settled
                } else if node.flags.color() == NodeFlags::DIRTY {
                    node.flags.remove(NodeFlags::QUEUED);
                    node.flags.set_color(NodeFlags::CLEAN);
                    1 // ready
                } else {
                    2 // CHECK: needs memo pull outside the lock
                }
            }
            None => 0,
        };
        if action == 1 {
            queue_subscription_ready(rt, id);
        } else if action == 2 {
            subs[remaining] = id;
            remaining += 1;
        }
    }
    subs.truncate(remaining);
    rt.pending_subscriptions = subs;
    remaining == 0
}

/// Finishes an effect run inside an already-held runtime lock.
#[inline]
fn finish_effect_locked(rt: &mut Runtime, id: NodeId, compute: EffectFn, ok: bool) {
    let needs_sweep = if let Some(n) = rt.nodes.get_mut(id) {
        if let NodeKind::Effect { compute: slot } = &mut n.kind {
            *slot = Some(compute);
        }
        n.flags.remove(NodeFlags::RUNNING);
        n.flags.set_color(if ok {
            NodeFlags::CLEAN
        } else {
            NodeFlags::DIRTY
        });
        if n.sources.len() <= n.cursor as usize {
            n.run = 0;
            n.cursor = 0;
            false
        } else {
            true
        }
    } else {
        false
    };
    if needs_sweep {
        end_run(rt, id);
    }
}

impl Runtime {
    /// Runs the **pull** phase: drains the queued-effect set and re-runs each dirty
    /// effect via `update_if_necessary`, settling the graph glitch-free (SOUL §3.1).
    /// Called at every frame boundary by the umbrella `App::frame` (§8.1).
    ///
    /// Buffer discipline (§4): the queued effects are drained into a persistent
    /// scratch (both buffers retain capacity), so an effect that re-queues another
    /// effect mid-flush does so without a heap allocation once warm.
    ///
    /// A flush keeps draining until the queues are empty, because effects may
    /// write signals that queue more effects. It gives up after
    /// [`MAX_FLUSH_ROUNDS`] (1000) drain rounds, which means effects are feeding
    /// each other forever (a reactive cycle). In debug builds that is a bug and
    /// panics with the queued node ids after clearing the queues. In release
    /// builds the flush logs the cycle once to stderr and returns with the
    /// remaining work still queued, so the next flush continues it; the frame
    /// loop keeps running instead of hanging or aborting.
    pub fn flush() {
        // O(1) lock-free exit when nothing is queued and no flusher is active.
        if !PENDING_WORK.load(Ordering::Acquire) {
            return;
        }
        // Fast path: when there are no effects and no concurrent flusher, direct
        // subscriptions settle in place without acquiring FLUSH_LOCK or running
        // user code.
        {
            let mut rt = RUNTIME.lock();
            if rt.pending_effects.is_empty()
                && rt.flushers == 0
                && (rt.pending_subscriptions.is_empty() || settle_direct_subscriptions(&mut rt))
            {
                PENDING_WORK.store(false, Ordering::Release);
                return;
            }
        }
        let _flush = FLUSH_LOCK.lock();
        let thread = thread_key();
        let mut rounds = 0usize;
        let mut rt = RUNTIME.lock();
        rt.flushers += 1;
        PENDING_WORK.store(true, Ordering::Release);
        let mut guard = FlushGuard::entered();

        loop {
            if rt.pending_effects.is_empty() && rt.pending_subscriptions.is_empty() {
                rt.flushers -= 1;
                update_pending_work(&rt);
                guard.disarm();
                return;
            }
            rounds += 1;
            if rounds > MAX_FLUSH_ROUNDS {
                // Effects keep re-queueing each other: a reactive cycle.
                let nodes = format!(
                    "effects {:?}, subscriptions {:?}",
                    rt.pending_effects, rt.pending_subscriptions
                );
                if cfg!(debug_assertions) {
                    clear_queues(&mut rt);
                    rt.flushers -= 1;
                    update_pending_work(&rt);
                    guard.disarm();
                    drop(rt);
                    panic!(
                        "reactive cycle: flush still has queued work after \
                         {MAX_FLUSH_ROUNDS} rounds ({nodes})"
                    );
                }
                if !FLUSH_CYCLE_LOGGED.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "schnellui::signal: reactive cycle, flush stopped after \
                         {MAX_FLUSH_ROUNDS} rounds ({nodes})"
                    );
                }
                rt.flushers -= 1;
                update_pending_work(&rt);
                guard.disarm();
                return;
            }
            // Take the scratch pool and refill it from the drained queue. A
            // same-thread nested flush simply borrows a fresh empty buffer.
            let mut scratch = std::mem::take(&mut rt.flush_scratch);
            scratch.clear();
            scratch.append(&mut rt.pending_effects);
            let mut subscription_scratch = std::mem::take(&mut rt.subscription_flush_scratch);
            subscription_scratch.clear();
            subscription_scratch.append(&mut rt.pending_subscriptions);
            // Drained nodes may be queued again by the work below.
            for &id in scratch.iter().chain(subscription_scratch.iter()) {
                if let Some(node) = rt.nodes.get_mut(id) {
                    node.flags.remove(NodeFlags::QUEUED);
                }
            }

            // Batched direct-effect execution: finishing effect `i` and preparing
            // effect `i + 1` share one runtime lock instead of six.
            let mut saved_observer: Option<Option<NodeId>> = None;
            let mut idx = 0usize;
            while idx < scratch.len() {
                let id = scratch[idx];
                idx += 1;
                let action = match rt.nodes.get_mut(id) {
                    None => 0,
                    Some(node)
                        if node.flags.contains(NodeFlags::RUNNING)
                            || node.flags.color() == NodeFlags::CLEAN =>
                    {
                        0
                    }
                    Some(node) if node.flags.color() == NodeFlags::DIRTY => {
                        if matches!(node.kind, NodeKind::Effect { compute: Some(_) }) {
                            1 // direct dirty effect
                        } else {
                            2 // non-effect or missing compute -> general path
                        }
                    }
                    Some(_) => 2, // CHECK -> needs pull
                };
                if action == 0 {
                    continue;
                }
                if action == 2 {
                    if let Some(orig) = saved_observer.take() {
                        replace_current_observer_for(&mut rt, thread, orig);
                    }
                    drop(rt);
                    update_if_necessary(id);
                    rt = RUNTIME.lock();
                    continue;
                }

                // Fast path: direct DIRTY effect, prepared under the current lock.
                let mut grave = Graveyard::new();
                if rt
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.flags.contains(NodeFlags::HAS_CHILDREN))
                {
                    dispose_children(&mut rt, id, &mut grave);
                }
                rt.run_counter += 1;
                let run = rt.run_counter;
                let compute = match rt.nodes.get_mut(id) {
                    Some(n) => {
                        n.run = run;
                        n.cursor = 0;
                        n.flags.insert(NodeFlags::RUNNING);
                        match &mut n.kind {
                            NodeKind::Effect { compute } => compute.take(),
                            _ => None,
                        }
                    }
                    None => None,
                };
                let Some(mut compute) = compute else {
                    if !grave.is_empty() {
                        if let Some(orig) = saved_observer.take() {
                            replace_current_observer_for(&mut rt, thread, orig);
                        }
                        drop(rt);
                        drop_graveyard(grave);
                        rt = RUNTIME.lock();
                    }
                    continue;
                };
                if saved_observer.is_none() {
                    saved_observer = Some(replace_current_observer_for(&mut rt, thread, Some(id)));
                } else {
                    set_current_observer_for(&mut rt, thread, id);
                }

                // Run user effect outside the runtime lock.
                drop(rt);
                let outcome = catch_unwind(AssertUnwindSafe(&mut compute));
                rt = RUNTIME.lock();

                finish_effect_locked(&mut rt, id, compute, outcome.is_ok());
                if outcome.is_err() || !grave.is_empty() {
                    if let Some(orig) = saved_observer.take() {
                        replace_current_observer_for(&mut rt, thread, orig);
                    }
                    if let Err(payload) = outcome {
                        scratch.clear();
                        subscription_scratch.clear();
                        rt.flush_scratch = scratch;
                        rt.subscription_flush_scratch = subscription_scratch;
                        drop(rt);
                        if !grave.is_empty() {
                            let _ = catch_unwind(AssertUnwindSafe(|| drop_graveyard(grave)));
                        }
                        resume_unwind(payload);
                    }
                    drop(rt);
                    let dropped = catch_unwind(AssertUnwindSafe(|| drop_graveyard(grave)));
                    if let Err(payload) = dropped {
                        resume_unwind(payload);
                    }
                    rt = RUNTIME.lock();
                }
            }
            if let Some(orig) = saved_observer.take() {
                replace_current_observer_for(&mut rt, thread, orig);
            }

            // Settle subscriptions: direct DIRTY ones finish inline under this lock;
            // only CHECK ones release the lock for memo pulls.
            let mut sub_idx = 0usize;
            while sub_idx < subscription_scratch.len() {
                let id = subscription_scratch[sub_idx];
                sub_idx += 1;
                let action = match rt.nodes.get_mut(id) {
                    None => 0,
                    Some(node)
                        if node.flags.contains(NodeFlags::RUNNING)
                            || node.flags.color() == NodeFlags::CLEAN =>
                    {
                        0
                    }
                    Some(node) if node.flags.color() == NodeFlags::DIRTY => {
                        node.flags.set_color(NodeFlags::CLEAN);
                        1
                    }
                    Some(_) => 2,
                };
                if action == 1 {
                    queue_subscription_ready(&mut rt, id);
                } else if action == 2 {
                    drop(rt);
                    update_if_necessary(id);
                    rt = RUNTIME.lock();
                }
            }

            scratch.clear();
            subscription_scratch.clear();
            rt.flush_scratch = scratch;
            rt.subscription_flush_scratch = subscription_scratch;
        }
    }

    /// O(1) gate: the monotonic global version, bumped on every real value change.
    #[inline]
    pub fn global_version() -> u64 {
        GLOBAL_VERSION.load(Ordering::Acquire)
    }

    /// Number of live nodes in the arena (diagnostics/tests).
    pub fn node_count() -> usize {
        RUNTIME.lock().nodes.len()
    }

    /// Number of live nodes owned by `scope`, directly or through a nested
    /// scope, not counting `scope` itself. The arena is process-global and
    /// tests run in parallel, so a test that counts its own nodes counts them
    /// under a scope it made; [`Self::node_count`] moves with every other test.
    #[cfg(test)]
    pub(crate) fn node_count_under(scope: super::Scope) -> usize {
        let rt = RUNTIME.lock();
        let mut pending = vec![scope.id];
        let mut count = 0;
        while let Some(id) = pending.pop() {
            if let Some(owned) = rt.scopes.get(id) {
                count += owned.len();
                pending.extend(owned.iter().copied());
            }
        }
        count
    }
}

/// Runs `f` without the calling thread's current reactive observer.
///
/// Reads inside `f` do not become dependencies of the enclosing memo, effect,
/// or manual subscription. The prior observer is restored even if `f` panics.
/// Prefer [`Signal::peek`] or [`Memo::peek`] for one untracked closure read.
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    let previous = {
        let mut rt = RUNTIME.lock();
        replace_current_observer(&mut rt, None)
    };
    let result = catch_unwind(AssertUnwindSafe(f));
    let mut rt = RUNTIME.lock();
    replace_current_observer(&mut rt, previous);
    drop(rt);
    match result {
        Ok(value) => value,
        Err(payload) => resume_unwind(payload),
    }
}

// --- internal helpers ---

pub(crate) static NEXT_THREAD_KEY: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Cached per-thread key for the runtime's observer/scope tables. Cheaper than
    /// `std::thread::current()`, which clones an `Arc` on every call. This is only
    /// a lookup key; the tables themselves stay runtime fields (Directive #7).
    pub(crate) static THREAD_KEY: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn thread_key() -> u64 {
    THREAD_KEY.with(|key| {
        let value = key.get();
        if value != 0 {
            return value;
        }
        let value = NEXT_THREAD_KEY.fetch_add(1, Ordering::Relaxed);
        key.set(value);
        value
    })
}

/// Returns the observer installed for the calling thread. User computes run
/// without the arena lock, so several threads may legitimately have active
/// tracking contexts at once.
#[inline]
pub(crate) fn current_observer(rt: &Runtime) -> Option<NodeId> {
    match rt.current_observers.as_slice() {
        [] => None,
        [(owner, observer)] => (*owner == thread_key()).then_some(*observer),
        slice => {
            let thread = thread_key();
            slice
                .iter()
                .find_map(|&(owner, observer)| (owner == thread).then_some(observer))
        }
    }
}

/// Replaces `thread`'s observer and returns its previous value.
#[inline]
pub(crate) fn replace_current_observer_for(
    rt: &mut Runtime,
    thread: u64,
    next: Option<NodeId>,
) -> Option<NodeId> {
    let position = rt
        .current_observers
        .iter()
        .position(|(owner, _)| *owner == thread);
    match (position, next) {
        (Some(index), Some(observer)) => Some(std::mem::replace(
            &mut rt.current_observers[index].1,
            observer,
        )),
        (Some(index), None) => Some(rt.current_observers.swap_remove(index).1),
        (None, Some(observer)) => {
            rt.current_observers.push((thread, observer));
            None
        }
        (None, None) => None,
    }
}

/// Overwrites `thread`'s already-installed observer slot in place (or pushes if
/// absent). Used by batched effect/subscription runners to switch observers
/// without removing and re-pushing the thread's entry.
#[inline]
pub(crate) fn set_current_observer_for(rt: &mut Runtime, thread: u64, observer: NodeId) {
    match rt.current_observers.as_mut_slice() {
        [(owner, slot)] if *owner == thread => {
            *slot = observer;
        }
        slice => {
            for (owner, slot) in slice.iter_mut() {
                if *owner == thread {
                    *slot = observer;
                    return;
                }
            }
            rt.current_observers.push((thread, observer));
        }
    }
}

/// Replaces the calling thread's observer and returns its previous value. The
/// small inline table keeps the ordinary one-thread UI path allocation-free.
pub(crate) fn replace_current_observer(rt: &mut Runtime, next: Option<NodeId>) -> Option<NodeId> {
    replace_current_observer_for(rt, thread_key(), next)
}

/// Returns the ownership scope installed for the calling thread.
pub(crate) fn current_scope(rt: &Runtime) -> Option<NodeId> {
    let thread = thread_key();
    rt.current_scopes
        .iter()
        .find_map(|(owner, scope)| (*owner == thread).then_some(*scope))
}

/// Replaces the calling thread's ownership scope and returns its previous one.
/// The inline table mirrors `current_observers` so the ordinary UI path remains
/// allocation-free after warmup.
pub(crate) fn replace_current_scope(rt: &mut Runtime, next: Option<NodeId>) -> Option<NodeId> {
    let thread = thread_key();
    let position = rt
        .current_scopes
        .iter()
        .position(|(owner, _)| *owner == thread);
    match (position, next) {
        (Some(index), Some(scope)) => {
            Some(std::mem::replace(&mut rt.current_scopes[index].1, scope))
        }
        (Some(index), None) => Some(rt.current_scopes.swap_remove(index).1),
        (None, Some(scope)) => {
            rt.current_scopes.push((thread, scope));
            None
        }
        (None, None) => None,
    }
}

// --- dependency edges (SOUL §3.1 slot reuse) ---
//
// Invariant: `a.sources[i] == Edge { node: b, back: j }` exactly when
// `b.observers[j] == Edge { node: a, back: i }`. Every mutation below keeps both
// halves in step, so no operation searches a list.

// Test-only count of edges created or destroyed, to prove that a run with
// unchanged dependencies does no edge work at all.
#[cfg(test)]
thread_local! {
    pub(crate) static EDGE_CHANGES: Cell<usize> = const { Cell::new(0) };
}

#[inline]
pub(crate) fn count_edge_change() {
    #[cfg(test)]
    EDGE_CHANGES.with(|count| count.set(count.get() + 1));
}

/// Ends the run of `id`: sweeps the sources it did not read again.
pub(crate) fn end_run(rt: &mut Runtime, id: NodeId) {
    loop {
        let Some(node) = rt.nodes.get(id) else {
            return;
        };
        let len = node.sources.len();
        if len <= node.cursor as usize {
            break;
        }
        unlink_edge(rt, id, len - 1);
    }
    if let Some(node) = rt.nodes.get_mut(id) {
        node.run = 0;
        node.cursor = 0;
    }
}

/// Re-points the mirror of `observer.sources[slot]` (and the dedupe mark) at `slot`
/// after that entry moved.
pub(crate) fn fix_source_slot(rt: &mut Runtime, observer: NodeId, slot: usize) {
    let Some(node) = rt.nodes.get(observer) else {
        return;
    };
    let run = node.run;
    let edge = node.sources[slot];
    if let Some(source) = rt.nodes.get_mut(edge.node) {
        source.observers[edge.back as usize].back = slot as u32;
        if run != 0 && source.mark_run == run && source.mark_observer == observer {
            source.mark_slot = slot as u32;
        }
    }
}

/// Re-points the mirror of `source.observers[slot]` at `slot` after that entry moved.
pub(crate) fn fix_observer_slot(rt: &mut Runtime, source: NodeId, slot: usize) {
    let Some(node) = rt.nodes.get(source) else {
        return;
    };
    let edge = node.observers[slot];
    if let Some(observer) = rt.nodes.get_mut(edge.node) {
        observer.sources[edge.back as usize].back = slot as u32;
    }
}

/// Removes `source.observers[slot]` with an O(1) `swap_remove`.
pub(crate) fn remove_observer_slot(rt: &mut Runtime, source: NodeId, slot: usize) {
    let Some(node) = rt.nodes.get_mut(source) else {
        return;
    };
    node.observers.swap_remove(slot);
    if slot < node.observers.len() {
        fix_observer_slot(rt, source, slot);
    }
}

/// Removes `observer.sources[slot]` with an O(1) `swap_remove`. While the observer
/// runs, the confirmed prefix `sources[..cursor]` stays contiguous: a confirmed
/// slot is first swapped to the end of the prefix and the prefix shrinks.
pub(crate) fn remove_source_slot(rt: &mut Runtime, observer: NodeId, slot: usize) {
    let Some(node) = rt.nodes.get_mut(observer) else {
        return;
    };
    let mut slot = slot;
    if node.run != 0 && slot < node.cursor as usize {
        let last = node.cursor as usize - 1;
        node.cursor -= 1;
        if slot != last {
            node.sources.swap(slot, last);
            fix_source_slot(rt, observer, slot);
            fix_source_slot(rt, observer, last);
        }
        slot = last;
    }
    let Some(node) = rt.nodes.get_mut(observer) else {
        return;
    };
    node.sources.swap_remove(slot);
    if slot < node.sources.len() {
        fix_source_slot(rt, observer, slot);
    }
}

/// Destroys the edge `observer.sources[slot]` together with its mirror.
pub(crate) fn unlink_edge(rt: &mut Runtime, observer: NodeId, slot: usize) {
    let Some(node) = rt.nodes.get(observer) else {
        return;
    };
    let edge = node.sources[slot];
    count_edge_change();
    // The observer half goes first: its reshuffle still finds this edge's mirror
    // in place, which is removed right after.
    remove_source_slot(rt, observer, slot);
    remove_observer_slot(rt, edge.node, edge.back as usize);
}

/// Removes every source edge of `observer` (not part of a run).
pub(crate) fn unlink_all_sources(rt: &mut Runtime, observer: NodeId) {
    while let Some(len) = rt
        .nodes
        .get(observer)
        .map(|node| node.sources.len())
        .filter(|&len| len > 0)
    {
        unlink_edge(rt, observer, len - 1);
    }
}

/// Records `source` as a dependency of the currently-tracking observer (§3.3)
/// and returns a shared reference to `source`'s node in two lookups on the
/// steady-state confirmed-edge path.
#[inline]
pub(crate) fn track_read_and_get(rt: &mut Runtime, source: NodeId) -> Option<&Node> {
    let Some(observer) = current_observer(rt) else {
        return rt.nodes.get(source);
    };
    if observer == source {
        return rt.nodes.get(source);
    }
    if let Some(obs) = rt.nodes.get_mut(observer) {
        let run = obs.run;
        if run == 0 {
            return rt.nodes.get(source);
        }
        let cursor = obs.cursor as usize;
        if obs.sources.get(cursor).is_some_and(|e| e.node == source) {
            // Same source in the same position as last run: confirm in place.
            obs.cursor += 1;
            let src = rt.nodes.get_mut(source)?;
            src.mark_observer = observer;
            src.mark_run = run;
            src.mark_slot = cursor as u32;
            return Some(&*src);
        }
    } else {
        return rt.nodes.get(source);
    }
    track_read_slow(rt, observer, source);
    rt.nodes.get(source)
}

/// Records `source` as a dependency of the currently-tracking observer (§3.3).
///
/// The observer's previous source list is reused as a template. A read of the same
/// source at the cursor confirms the existing edge and touches nothing else, so
/// unchanged dependencies cost O(1) per read with no allocation. A different
/// source replaces the stale slot. A source already read in this run is found
/// through its mark and ignored.
#[inline]
pub(crate) fn track_read(rt: &mut Runtime, source: NodeId) {
    let _ = track_read_and_get(rt, source);
}

#[cold]
fn track_read_slow(rt: &mut Runtime, observer: NodeId, source: NodeId) {
    let Some(node) = rt.nodes.get(observer) else {
        return;
    };
    let (run, cursor, len) = (node.run, node.cursor as usize, node.sources.len());
    let stale = node.sources.get(cursor).copied();
    let Some(src) = rt.nodes.get(source) else {
        return;
    };

    if src.mark_run == run && src.mark_observer == observer {
        let slot = src.mark_slot as usize;
        let confirmed = slot < cursor && rt.nodes[observer].sources[slot].node == source;
        if confirmed {
            return; // already a dependency from earlier in this run
        }
    }

    // New dependency at the cursor. A stale slot there is recycled.
    if let Some(edge) = stale {
        count_edge_change();
        remove_observer_slot(rt, edge.node, edge.back as usize);
    }
    count_edge_change();
    let src = rt.nodes.get_mut(source).expect("source checked above");
    let back = src.observers.len() as u32;
    src.observers.push(Edge {
        node: observer,
        back: cursor as u32,
    });
    src.mark_observer = observer;
    src.mark_run = run;
    src.mark_slot = cursor as u32;
    let obs = rt.nodes.get_mut(observer).expect("observer checked above");
    let edge = Edge { node: source, back };
    if cursor < len {
        obs.sources[cursor] = edge;
    } else {
        obs.sources.push(edge);
    }
    obs.cursor += 1;
}

/// Empties both pending queues and their `QUEUED` bits.
pub(crate) fn clear_queues(rt: &mut Runtime) {
    let effects = std::mem::take(&mut rt.pending_effects);
    let subscriptions = std::mem::take(&mut rt.pending_subscriptions);
    for &id in effects.iter().chain(subscriptions.iter()) {
        if let Some(node) = rt.nodes.get_mut(id) {
            node.flags.remove(NodeFlags::QUEUED);
        }
    }
    rt.pending_effects = effects;
    rt.pending_effects.clear();
    rt.pending_subscriptions = subscriptions;
    rt.pending_subscriptions.clear();
    update_pending_work(rt);
}

/// **PUSH** propagation from a changed node: direct observers → `Dirty`, deeper
/// descendants → `Check`, effects queued (SOUL §3.1). Iterative, holds the lock
/// only over arena bookkeeping (no user code), uses a pooled scratch stack so it
/// allocates nothing once warm.
pub(crate) fn propagate_change(rt: &mut Runtime, changed: NodeId) {
    let Some(changed_node) = rt.nodes.get_mut(changed) else {
        return;
    };
    if changed_node.observers.is_empty() {
        return;
    }
    let obs = std::mem::take(&mut changed_node.observers);
    let mut stack = std::mem::take(&mut rt.propagate_stack);
    stack.clear();
    let mut queued_any = false;

    // Direct observers of `changed`: mark DIRTY in one lookup each and only
    // push to the transitive stack when a direct observer itself has observers.
    for edge in &obs {
        let id = edge.node;
        let Some(node) = rt.nodes.get_mut(id) else {
            continue;
        };
        if node.flags.contains(NodeFlags::RUNNING) {
            if running_elsewhere(&rt.lends, id) {
                node.flags.insert(NodeFlags::STALE);
            }
            continue;
        }
        if node.flags.color() == NodeFlags::DIRTY {
            continue;
        }
        node.flags.set_color(NodeFlags::DIRTY);
        match node.kind {
            NodeKind::Effect { .. } if !node.flags.contains(NodeFlags::QUEUED) => {
                node.flags.insert(NodeFlags::QUEUED);
                rt.pending_effects.push(id);
                queued_any = true;
            }
            NodeKind::Subscription { .. } if !node.flags.contains(NodeFlags::QUEUED) => {
                node.flags.insert(NodeFlags::QUEUED);
                rt.pending_subscriptions.push(id);
                queued_any = true;
            }
            _ => {}
        }
        if !node.observers.is_empty() {
            for child in &node.observers {
                stack.push(child.node);
            }
        }
    }
    if let Some(changed_node) = rt.nodes.get_mut(changed) {
        changed_node.observers = obs;
    }

    // Transitive descendants: mark CHECK.
    while let Some(id) = stack.pop() {
        let Some(node) = rt.nodes.get_mut(id) else {
            continue;
        };
        if node.flags.contains(NodeFlags::RUNNING) {
            if running_elsewhere(&rt.lends, id) {
                node.flags.insert(NodeFlags::STALE);
            }
            continue;
        }
        let cur = node.flags.color();
        if cur != NodeFlags::CLEAN {
            continue; // already DIRTY or CHECK
        }
        node.flags.set_color(NodeFlags::CHECK);
        match node.kind {
            NodeKind::Effect { .. } if !node.flags.contains(NodeFlags::QUEUED) => {
                node.flags.insert(NodeFlags::QUEUED);
                rt.pending_effects.push(id);
                queued_any = true;
            }
            NodeKind::Subscription { .. } if !node.flags.contains(NodeFlags::QUEUED) => {
                node.flags.insert(NodeFlags::QUEUED);
                rt.pending_subscriptions.push(id);
                queued_any = true;
            }
            _ => {}
        }
        if !node.observers.is_empty() {
            for child in &node.observers {
                stack.push(child.node);
            }
        }
    }
    rt.propagate_stack = stack;
    if queued_any {
        PENDING_WORK.store(true, Ordering::Release);
    }
}

/// One level of the explicit `update_if_necessary` stack: a node and the index of
/// the next source to verify.
pub(crate) struct PullFrame {
    pub(crate) id: NodeId,
    pub(crate) next: u32,
}

/// `true` when reading `id` needs no pull: clean, running (it reads its own stale
/// cache, as before) or gone.
#[inline]
pub(crate) fn is_settled(rt: &Runtime, id: NodeId) -> bool {
    rt.nodes
        .get(id)
        .is_none_or(|n| n.flags.contains(NodeFlags::RUNNING) || n.flags.color() == NodeFlags::CLEAN)
}

/// Locks the runtime with `id` settled. A clean node costs exactly one lock
/// acquisition; otherwise the pull runs first and the lock is taken again.
pub(crate) fn settle(id: NodeId) -> MutexGuard<'static, Runtime> {
    let rt = RUNTIME.lock();
    if is_settled(&rt, id) {
        return rt;
    }
    update_if_necessary_locked(rt, id);
    RUNTIME.lock()
}

/// **PULL**: ensures `id` holds a valid value (SOUL §3.1). `Clean` → nothing;
/// `Check` → verify sources in read order, stopping at the first that resolves
/// `Dirty`; `Dirty` (or a source turned us `Dirty`) → recompute.
///
/// The walk down the source graph is an explicit pooled stack, so a 100k-deep memo
/// chain does not grow the call stack. Each step never holds the lock across
/// recompute (which runs user code).
pub(crate) fn update_if_necessary(root: NodeId) {
    let rt = RUNTIME.lock();
    if is_settled(&rt, root) {
        return;
    }
    update_if_necessary_locked(rt, root);
}

fn update_if_necessary_locked(mut rt: MutexGuard<'static, Runtime>, root: NodeId) {
    // Fast path: root is already DIRTY -> recompute directly without touching pull_pool.
    if rt.nodes.get(root).is_some_and(|n| {
        !n.flags.contains(NodeFlags::RUNNING) && n.flags.color() == NodeFlags::DIRTY
    }) {
        recompute_locked(rt, root);
        return;
    }

    let mut stack = rt.pull_pool.pop().unwrap_or_default();
    stack.clear();
    stack.push(PullFrame { id: root, next: 0 });
    loop {
        let Some(frame) = stack.last_mut() else {
            rt.pull_pool.push(stack);
            return;
        };
        let id = frame.id;
        let Some(node) = rt.nodes.get(id) else {
            stack.pop();
            continue;
        };
        if node.flags.contains(NodeFlags::RUNNING) {
            stack.pop();
            continue;
        }
        match node.flags.color() {
            NodeFlags::CLEAN => {
                stack.pop();
                continue;
            }
            NodeFlags::DIRTY => {
                recompute_locked(rt, id);
                stack.pop();
                rt = RUNTIME.lock();
                continue;
            }
            _ => {}
        }
        // CHECK: descend into the next source that is not settled. The frame
        // resumes after it, and a source that really changed has marked us DIRTY.
        let mut next = frame.next as usize;
        let mut unsettled = None;
        while let Some(edge) = node.sources.get(next) {
            next += 1;
            if !is_settled(&rt, edge.node) {
                unsettled = Some(edge.node);
                break;
            }
        }
        frame.next = next as u32;
        match unsettled {
            Some(source) => stack.push(PullFrame {
                id: source,
                next: 0,
            }),
            None => {
                // No source resolved dirty → the cache is trustworthy after all.
                if let Some(n) = rt.nodes.get_mut(id) {
                    n.flags.set_color(NodeFlags::CLEAN);
                }
                stack.pop();
            }
        }
    }
}

enum TakenCompute {
    Memo(Option<ComputeFn>, Option<AnyCell>),
    Effect(Option<EffectFn>),
}

/// Recomputes a dirty compute node (SOUL §3.1) starting from an already-held
/// runtime lock. Releases the lock before running user code.
fn recompute_locked(mut rt: MutexGuard<'static, Runtime>, id: NodeId) {
    let mut grave = Graveyard::new();
    let thread = thread_key();
    let (taken, prev) = {
        let (running, has_children, is_memo, is_effect, is_subscription) = match rt.nodes.get(id) {
            Some(n) => (
                n.flags.contains(NodeFlags::RUNNING),
                n.flags.contains(NodeFlags::HAS_CHILDREN),
                matches!(n.kind, NodeKind::Memo { .. }),
                matches!(n.kind, NodeKind::Effect { .. }),
                matches!(n.kind, NodeKind::Subscription { .. }),
            ),
            None => return,
        };
        if running {
            return;
        }
        if !is_memo && !is_effect {
            if is_subscription {
                if let Some(n) = rt.nodes.get_mut(id) {
                    n.flags.set_color(NodeFlags::CLEAN);
                }
                queue_subscription_ready(&mut rt, id);
                return;
            }
            // A plain signal or scope can never be dirty legitimately; treat as clean.
            if let Some(n) = rt.nodes.get_mut(id) {
                n.flags.set_color(NodeFlags::CLEAN);
            }
            return;
        }
        if is_memo && rt.nodes.get(id).is_some_and(|n| n.value_ref().is_none()) {
            // A reader holds the cell. Wait for another thread's read to end and
            // start over; this thread's own read further up the stack keeps the
            // old value and leaves the memo dirty.
            match borrow_value(&mut rt, id, false) {
                Borrowed::Lent(cell) => {
                    let orphan = return_value(&mut rt, id, cell);
                    debug_assert!(orphan.is_none(), "the lock was held since the borrow");
                    return recompute_locked(rt, id);
                }
                Borrowed::Shared(_) | Borrowed::Conflict | Borrowed::Gone => return,
            }
        }

        if has_children {
            dispose_children(&mut rt, id, &mut grave);
        }
        rt.run_counter += 1;
        let run = rt.run_counter;
        let taken = {
            let n = rt.nodes.get_mut(id).unwrap();
            n.run = run;
            n.cursor = 0;
            n.flags.insert(NodeFlags::RUNNING);
            match &mut n.kind {
                NodeKind::Memo { compute, value, .. } => {
                    TakenCompute::Memo(compute.take(), value.take())
                }
                NodeKind::Effect { compute } => TakenCompute::Effect(compute.take()),
                _ => unreachable!(),
            }
        };
        {
            // Readers on other threads wait for a memo's new value instead of
            // finding the cell missing, and a write from another thread during
            // the run can tell that it came from elsewhere (see `STALE`).
            rt.lends.push(Lend {
                node: id,
                thread,
                shared: None,
            });
        }
        let prev = replace_current_observer_for(&mut rt, thread, Some(id));
        (taken, prev)
    };
    drop(rt);

    // --- user code runs here, lock released, deps re-track via track_read ---
    let mut taken = taken;
    let outcome = catch_unwind(AssertUnwindSafe(|| match &mut taken {
        TakenCompute::Memo(Some(c), Some(v)) => c(&mut **v),
        TakenCompute::Effect(Some(f)) => {
            f();
            false
        }
        _ => false,
    }));
    let changed = matches!(outcome, Ok(true));

    let mut rt = RUNTIME.lock();
    replace_current_observer_for(&mut rt, thread, prev);
    end_lend(&mut rt, id);
    let mut stale = false;
    let (existed, needs_sweep) = if let Some(n) = rt.nodes.get_mut(id) {
        match (taken, &mut n.kind) {
            (TakenCompute::Memo(c, v), NodeKind::Memo { compute, value, .. }) => {
                *compute = c;
                *value = v;
            }
            (TakenCompute::Effect(c), NodeKind::Effect { compute }) => {
                *compute = c;
            }
            _ => {}
        }
        n.flags.remove(NodeFlags::RUNNING);
        stale = n.flags.contains(NodeFlags::STALE);
        n.flags.remove(NodeFlags::STALE);
        // A panicked compute stays dirty so the next pull retries it, and so
        // does one that read a source another thread changed meanwhile.
        n.flags.set_color(if outcome.is_ok() && !stale {
            NodeFlags::CLEAN
        } else {
            NodeFlags::DIRTY
        });
        if changed {
            n.version = n.version.wrapping_add(1);
        }
        let sweep = if n.sources.len() <= n.cursor as usize {
            n.run = 0;
            n.cursor = 0;
            false
        } else {
            true
        };
        (true, sweep)
    } else {
        (false, false) // node was disposed mid-compute; drop compute + cell
    };
    if needs_sweep {
        end_run(&mut rt, id);
    }
    if existed && changed {
        bump_global_version(&mut rt);
        propagate_change(&mut rt, id);
    }
    if existed && stale {
        rerun_stale(&mut rt, id, changed);
    }
    drop(rt);
    if existed && (changed || stale) {
        notify_change();
    }
    // The previous run's children drop now: the node is no longer RUNNING and no
    // observer is installed, so a `Drop` that reads a signal adds no edge and a
    // panicking `Drop` cannot leave the node stuck.
    if !grave.is_empty() {
        let dropped = catch_unwind(AssertUnwindSafe(|| drop_graveyard(grave)));
        match (outcome, dropped) {
            (Err(payload), _) | (_, Err(payload)) => resume_unwind(payload),
            _ => {}
        }
    } else if let Err(payload) = outcome {
        resume_unwind(payload);
    }
}
