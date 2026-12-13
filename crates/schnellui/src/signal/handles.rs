//! The `Copy` handles ([`Signal`], [`Memo`], [`Effect`]) and their constructors.

use super::*;

/// Why [`read_value`] could not read a cell.
pub(crate) enum ReadFailure {
    Gone,
    /// The same thread is writing the value (or recomputing the memo) further
    /// up its stack.
    Conflict,
}

impl ReadFailure {
    pub(crate) fn panic(self, what: &str) -> ! {
        match self {
            ReadFailure::Gone => panic!("{what} on a disposed node"),
            ReadFailure::Conflict => {
                panic!("{what} while this thread is updating or computing the same value")
            }
        }
    }
}

/// Runs `f` on a signal's or memo's value with the lock (`rt`) released. A
/// value another thread holds is waited for, and one this thread already reads
/// further up its stack is shared, so `f` may read the same value again.
pub(crate) fn read_value<R>(
    mut rt: MutexGuard<'static, Runtime>,
    id: NodeId,
    f: impl FnOnce(&(dyn Any + Send + Sync)) -> R,
) -> Result<R, ReadFailure> {
    match borrow_value(&mut rt, id, true) {
        Borrowed::Lent(cell) => {
            drop(rt);
            let result = catch_unwind(AssertUnwindSafe(|| f(&*cell)));
            let orphan = return_value(&mut RUNTIME.lock(), id, cell);
            drop(orphan);
            match result {
                Ok(value) => Ok(value),
                Err(payload) => resume_unwind(payload),
            }
        }
        Borrowed::Shared(cell) => {
            drop(rt);
            // SAFETY: `borrow_value` hands out a shared cell only to the thread
            // that lent it, whose outer read still holds the box.
            Ok(f(unsafe { cell.get() }))
        }
        Borrowed::Conflict => Err(ReadFailure::Conflict),
        Borrowed::Gone => Err(ReadFailure::Gone),
    }
}

/// The value in a memo's cell.
fn memo_value<T: 'static>(cell: &(dyn Any + Send + Sync)) -> &T {
    cell.downcast_ref::<Option<T>>()
        .expect("Memo cell type mismatch")
        .as_ref()
        .expect("Memo read before first computation")
}

/// A reactive value cell. `Copy` handle carrying only a [`NodeId`] (SOUL §3.1).
pub struct Signal<T: 'static> {
    pub(crate) id: NodeId,
    pub(crate) _pd: PhantomData<fn() -> T>,
}

impl<T: 'static> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: 'static> Copy for Signal<T> {}

impl<T: Send + Sync + 'static> Signal<T> {
    /// The underlying arena key (also this node's a11y/paint id, §6.2).
    #[inline]
    pub fn id(self) -> NodeId {
        self.id
    }

    /// Reads the current value by clone, running the pull phase first (SOUL §3.1).
    /// Records a dependency if a compute is currently tracking (§3.3).
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.read_clone()
            .unwrap_or_else(|failure| failure.panic("Signal::get"))
    }

    /// Non-panicking read: `None` if the owning scope was disposed (SOUL §3.1 —
    /// "disposed access returns `None` via `try_*`").
    pub fn try_get(self) -> Option<T>
    where
        T: Clone,
    {
        self.read_clone().ok()
    }

    fn read_clone(self) -> Result<T, ReadFailure>
    where
        T: Clone,
    {
        let mut rt = RUNTIME.lock();
        let Some(node) = track_read_and_get(&mut rt, self.id) else {
            return Err(ReadFailure::Gone);
        };
        if let Some(cell) = node.value_ref() {
            return cell.downcast_ref::<T>().cloned().ok_or(ReadFailure::Gone);
        }
        // The cell is lent out: wait for it, or share this thread's own read.
        read_value(rt, self.id, |cell| {
            cell.downcast_ref::<T>()
                .expect("Signal type mismatch")
                .clone()
        })
    }

    /// Reads by reference through a closure without cloning `T`. The value is
    /// lifted out of the arena and the lock released **before** `f` runs, so `f`
    /// may freely re-enter the runtime (§3.1 borrow-safety — never hold the lock
    /// across user code).
    ///
    /// `f` may read this signal again. Panics after disposal and when `f` runs
    /// inside a transaction on this signal.
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        let mut rt = RUNTIME.lock();
        track_read(&mut rt, self.id);
        read_value(rt, self.id, |cell| {
            f(cell.downcast_ref::<T>().expect("Signal type mismatch"))
        })
        .unwrap_or_else(|failure| failure.panic("Signal::with"))
    }

    /// Reads the current value by reference without recording a dependency.
    ///
    /// This is useful when a reactive producer already depends on a narrower
    /// invalidation signal but needs this signal only as a payload source. The
    /// runtime lock is released before `reader` runs. Panics after disposal; use
    /// [`Signal::try_peek`] when disposal is expected.
    pub fn peek<R>(self, reader: impl FnOnce(&T) -> R) -> R {
        self.try_peek(reader)
            .expect("Signal::peek on a disposed node")
    }

    /// Reads the current value by reference without recording a dependency, or
    /// returns `None` when the signal has been disposed.
    pub fn try_peek<R>(self, reader: impl FnOnce(&T) -> R) -> Option<R> {
        read_value(RUNTIME.lock(), self.id, |cell| {
            reader(cell.downcast_ref::<T>().expect("Signal type mismatch"))
        })
        .ok()
    }

    /// Alias for [`Signal::peek`] that makes the dependency behavior explicit.
    #[inline]
    pub fn read_untracked<R>(self, reader: impl FnOnce(&T) -> R) -> R {
        self.peek(reader)
    }

    /// Alias for [`Signal::try_peek`] that makes the dependency behavior explicit.
    #[inline]
    pub fn try_read_untracked<R>(self, reader: impl FnOnce(&T) -> R) -> Option<R> {
        self.try_peek(reader)
    }

    /// **PUSH**: overwrites the value, runs the opt-in equality gate, and on a real
    /// change marks direct observers `Dirty` / deeper `Check` and queues effects —
    /// no recomputation here (SOUL §3.1). The existing box is reused in place, so a
    /// `Copy`-typed signal `set` allocates nothing.
    pub fn set(self, value: T) {
        let mut rt = RUNTIME.lock();
        if rt
            .nodes
            .get(self.id)
            .is_some_and(|node| node.value_ref().is_none())
        {
            // The cell is lent out. Wait for another thread to hand it back; a
            // write from inside this thread's own read or update is dropped.
            match borrow_value(&mut rt, self.id, false) {
                Borrowed::Lent(cell) => {
                    let orphan = return_value(&mut rt, self.id, cell);
                    if orphan.is_some() {
                        drop(rt);
                        return;
                    }
                }
                Borrowed::Shared(_) | Borrowed::Conflict | Borrowed::Gone => return,
            }
        }
        let node = match rt.nodes.get_mut(self.id) {
            Some(n) => n,
            _ => return,
        };
        let NodeKind::Signal {
            value: cell,
            equals,
        } = &mut node.kind
        else {
            return;
        };
        let equals = *equals;
        let slot = match cell.as_mut().and_then(|v| v.downcast_mut::<T>()) {
            Some(s) => s,
            None => return,
        };
        // Opt-in equality gate is *free* on set: compare before overwrite (§3.1).
        if let Some(eq) = equals {
            if eq(slot as &dyn Any, &value as &dyn Any) {
                return; // no change → no version bump, no propagation
            }
        }
        // Reuse the existing allocation; the old value is dropped after the lock
        // is released because its `Drop` may re-enter the runtime.
        let old = std::mem::replace(slot, value);
        node.version = node.version.wrapping_add(1);
        bump_global_version(&mut rt);
        propagate_change(&mut rt, self.id);
        drop(rt);
        drop(old);
        notify_change();
    }

    /// **PUSH** via in-place mutation. Always fires (mutation is assumed to change);
    /// callers wanting change-suppression use an `equals`-gated signal (SOUL §3.1).
    /// The value box is lifted out (its allocation reused) so mutation runs without
    /// the lock and cannot re-enter under it. Another thread's read or update of
    /// the same signal is waited for; one by this thread further up its stack
    /// is a bug and panics, as a second `RefCell` borrow would.
    pub fn update(self, f: impl FnOnce(&mut T)) {
        let _ = self.try_transaction(f);
    }

    /// Mutates the value in place and returns the closure's result.
    ///
    /// The transaction is panic-safe: its value cell is restored to the arena
    /// before an unwind resumes, so later reads and mutations remain valid. A
    /// panic may follow a partial mutation, which is treated like any other
    /// mutation and therefore marks consumers dirty. Panics after disposal; use
    /// [`Signal::try_transaction`] when disposal is expected.
    pub fn transaction<R>(self, f: impl FnOnce(&mut T) -> R) -> R {
        self.try_transaction(f)
            .expect("Signal::transaction on a disposed node")
    }

    /// Mutates the value in place and returns the closure's result, or returns
    /// `None` without calling `f` after disposal. Panics, like
    /// [`Signal::update`], when this thread already reads or updates the signal.
    pub fn try_transaction<R>(self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut taken: Box<T> = {
            let mut rt = RUNTIME.lock();
            match borrow_value(&mut rt, self.id, false) {
                Borrowed::Lent(any) => any.downcast::<T>().expect("Signal type mismatch"),
                Borrowed::Gone => return None,
                Borrowed::Shared(_) | Borrowed::Conflict => {
                    drop(rt);
                    panic!("Signal updated while this thread is reading or updating it")
                }
            }
        };

        let result = catch_unwind(AssertUnwindSafe(|| f(&mut taken)));

        let mut rt = RUNTIME.lock();
        end_lend(&mut rt, self.id);
        let restored = if let Some(node) = rt.nodes.get_mut(self.id) {
            node.put_value(taken);
            node.version = node.version.wrapping_add(1);
            true
        } else {
            false
        };
        if restored {
            bump_global_version(&mut rt);
            propagate_change(&mut rt, self.id);
        }
        drop(rt);
        if restored {
            notify_change();
        }
        match result {
            Ok(value) if restored => Some(value),
            Ok(_) => None,
            Err(payload) => resume_unwind(payload),
        }
    }
}

/// A cached derived value: `compute` runs lazily on demand, stops propagation
/// when its value does not change (SOUL §3.1). `Copy` handle over a [`NodeId`].
pub struct Memo<T: 'static> {
    pub(crate) id: NodeId,
    pub(crate) _pd: PhantomData<fn() -> T>,
}

impl<T: 'static> Clone for Memo<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: 'static> Copy for Memo<T> {}

impl<T: 'static> Memo<T> {
    /// The underlying arena key.
    #[inline]
    pub fn id(self) -> NodeId {
        self.id
    }

    /// Reads the memo, running `update_if_necessary` first (SOUL §3.1 PULL).
    pub fn get(self) -> T
    where
        T: Clone,
    {
        self.try_get().expect("Memo::get on a disposed node")
    }

    /// Non-panicking read: `None` if disposed (SOUL §3.1). Settles the node
    /// (`update_if_necessary`) before cloning the cache, then subscribes the
    /// currently-tracking observer.
    pub fn try_get(self) -> Option<T>
    where
        T: Clone,
    {
        let mut rt = settle(self.id);
        let node = track_read_and_get(&mut rt, self.id)?;
        if let Some(cell) = node.value_ref() {
            return cell.downcast_ref::<Option<T>>().and_then(|opt| opt.clone());
        }
        // The cell is lent out (a recompute on another thread, say).
        read_value(rt, self.id, |cell| {
            cell.downcast_ref::<Option<T>>().and_then(|opt| opt.clone())
        })
        .ok()
        .flatten()
    }

    /// Reads by reference through a closure without cloning `T`. Settles the memo,
    /// lifts the cell out, releases the lock, then runs `f` (§3.1 borrow-safety).
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        let mut rt = settle(self.id);
        track_read(&mut rt, self.id);
        read_value(rt, self.id, |cell| f(memo_value::<T>(cell)))
            .unwrap_or_else(|failure| failure.panic("Memo::with"))
    }

    /// Reads the settled cached value without recording a dependency.
    ///
    /// The memo still tracks its own sources while it settles; only the caller's
    /// observer is excluded. Panics after disposal; use [`Memo::try_peek`] when
    /// disposal is expected.
    pub fn peek<R>(self, reader: impl FnOnce(&T) -> R) -> R {
        self.try_peek(reader)
            .expect("Memo::peek on a disposed node")
    }

    /// Reads the settled cached value without recording a dependency, or returns
    /// `None` after disposal.
    pub fn try_peek<R>(self, reader: impl FnOnce(&T) -> R) -> Option<R> {
        read_value(settle(self.id), self.id, |cell| {
            reader(memo_value::<T>(cell))
        })
        .ok()
    }

    /// Alias for [`Memo::peek`] that makes the dependency behavior explicit.
    #[inline]
    pub fn read_untracked<R>(self, reader: impl FnOnce(&T) -> R) -> R {
        self.peek(reader)
    }

    /// Alias for [`Memo::try_peek`] that makes the dependency behavior explicit.
    #[inline]
    pub fn try_read_untracked<R>(self, reader: impl FnOnce(&T) -> R) -> Option<R> {
        self.try_peek(reader)
    }
}

/// A reactive side effect (a `RenderEffect`-shaped node, §3.3): runs on creation,
/// re-runs when a tracked source changes, cancels on dispose.
#[derive(Clone, Copy)]
pub struct Effect {
    pub(crate) id: NodeId,
}

impl Effect {
    /// The underlying arena key.
    #[inline]
    pub fn id(self) -> NodeId {
        self.id
    }
}

// --- free constructors (SOUL §3.1 API) ---

/// Creates a signal with no equality gate: every `set` fires (SOUL §3.1).
pub fn create_signal<T: Send + Sync + 'static>(value: T) -> Signal<T> {
    let mut rt = RUNTIME.lock();
    let id = rt.nodes.insert(Node::signal(Box::new(value), None));
    attach_to_current_scope(&mut rt, id);
    Signal {
        id,
        _pd: PhantomData,
    }
}

/// Creates a signal with an **opt-in** equality gate — `set` only fires when
/// `equals(old, new)` is `false` (SOUL §3.1). Pass a bitwise comparator to dodge
/// the documented `NaN`-re-fires-forever footgun.
pub fn create_signal_equals<T: Send + Sync + 'static>(value: T, equals: EqualsFn) -> Signal<T> {
    let mut rt = RUNTIME.lock();
    let id = rt.nodes.insert(Node::signal(Box::new(value), Some(equals)));
    attach_to_current_scope(&mut rt, id);
    Signal {
        id,
        _pd: PhantomData,
    }
}

/// Creates a memo (derived, cached, lazily pulled) (SOUL §3.1).
/// `compute` reads other signals/memos; those reads auto-subscribe (§3.3).
///
/// Without an equality gate a memo reports *changed* every time it recomputes, so
/// it does not by itself prune propagation — opt in via [`create_memo_equals`].
pub fn create_memo<T: Send + Sync + Clone + 'static>(
    compute: impl FnMut() -> T + Send + 'static,
) -> Memo<T> {
    make_memo(compute, None)
}

/// Creates a memo with an **opt-in** equality gate (SOUL §3.1): the boundary stops
/// propagation when the recomputed value compares equal to the retained one
/// (double-buffered — the previous value is kept when unchanged). Pass a bitwise
/// comparator for `NaN`-safe pruning.
pub fn create_memo_equals<T: Send + Sync + Clone + 'static>(
    compute: impl FnMut() -> T + Send + 'static,
    equals: EqualsFn,
) -> Memo<T> {
    make_memo(compute, Some(equals))
}

pub(crate) fn make_memo<T: Send + Sync + Clone + 'static>(
    mut compute: impl FnMut() -> T + Send + 'static,
    equals: Option<EqualsFn>,
) -> Memo<T> {
    // The wrapper writes into an `Option<T>` cell (None until first computed). On
    // recompute it runs the opt-in equality gate, keeping the old value on a match
    // (double-buffer) and reporting `changed` accordingly (§3.1).
    let wrapper: ComputeFn = Box::new(move |slot: &mut dyn Any| {
        let new_val = compute(); // user code — runs with the lock released
        let cell = slot
            .downcast_mut::<Option<T>>()
            .expect("Memo cell type mismatch");
        let changed = match (equals, cell.as_ref()) {
            (Some(eq), Some(old)) => !eq(old as &dyn Any, &new_val as &dyn Any),
            _ => true, // no gate, or first computation → changed
        };
        if changed {
            *cell = Some(new_val);
        }
        changed
    });
    let cell: AnyCell = Box::new(None::<T>);
    let mut rt = RUNTIME.lock();
    let id = rt.nodes.insert(Node::memo(cell, wrapper));
    attach_to_current_scope(&mut rt, id);
    Memo {
        id,
        _pd: PhantomData,
    }
}

/// Creates an effect: runs once now (creating any nodes), re-runs on tracked
/// change, cancels when its scope disposes (SOUL §3.3).
pub fn create_effect(f: impl FnMut() + Send + 'static) -> Effect {
    let id = {
        let mut rt = RUNTIME.lock();
        let id = rt.nodes.insert(Node::effect(Box::new(f)));
        attach_to_current_scope(&mut rt, id);
        id
    };
    // First run is synchronous (§3.3), outside the lock so it can read signals.
    update_if_necessary(id);
    Effect { id }
}
