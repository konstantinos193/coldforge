//! Fine-grained reactivity: signals, memos and effects.
//!
//! Everything lives in a thread-local arena and handles are `Copy` ids into it, so closures can
//! capture a signal as often as they like. The browser runs islands on one thread; the server
//! renders each island synchronously inside a [`scope`] that frees its signals afterwards.
//!
//! A change runs dependent memos and effects in creation order from a queue, and a memo read
//! while it is out of date recomputes first, so an effect never sees a stale memo. A memo whose
//! value did not change (`PartialEq`) does not wake its own dependents.
//!
//! While the server renders an island, [`effect`] does nothing: effects are for the browser.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
struct NodeId {
    index: u32,
    generation: u32,
}

type Value = Rc<RefCell<Box<dyn Any>>>;

trait Compute {
    /// Run the computation, storing its result in `value` when it has one. Returns whether
    /// the stored value changed.
    fn run(&self, value: Option<&Value>) -> bool;
}

#[derive(Default)]
struct Node {
    generation: u32,
    alive: bool,
    /// Creation order: dependents run after what they were created from.
    order: u64,
    value: Option<Value>,
    compute: Option<Rc<dyn Compute>>,
    subscribers: Vec<NodeId>,
    sources: Vec<NodeId>,
    owned: Vec<NodeId>,
    /// Run before the node's next run and when it is disposed: see [`on_cleanup`].
    cleanups: Vec<Box<dyn FnOnce()>>,
    dirty: bool,
}

#[derive(Default)]
struct Runtime {
    nodes: RefCell<Vec<Node>>,
    free: RefCell<Vec<u32>>,
    next_order: Cell<u64>,
    /// The computation currently running, which records what it reads.
    observer: Cell<Option<NodeId>>,
    /// Where new nodes belong: disposed together with it.
    owner: Cell<Option<NodeId>>,
    queue: RefCell<BinaryHeap<Reverse<(u64, u32, u32)>>>,
    flushing: Cell<bool>,
}

thread_local! {
    static RUNTIME: Runtime = Runtime::default();
}

fn with_runtime<R>(f: impl FnOnce(&Runtime) -> R) -> R {
    RUNTIME.with(f)
}

impl Runtime {
    fn create(&self, value: Option<Value>, compute: Option<Rc<dyn Compute>>) -> NodeId {
        let order = self.next_order.get();
        self.next_order.set(order + 1);
        let mut nodes = self.nodes.borrow_mut();
        let index = match self.free.borrow_mut().pop() {
            Some(index) => index,
            None => {
                nodes.push(Node::default());
                u32::try_from(nodes.len() - 1).unwrap_or(u32::MAX)
            }
        };
        let Some(node) = nodes.get_mut(index as usize) else {
            panic!("coldforge: too many signals");
        };
        node.alive = true;
        node.order = order;
        node.value = value;
        node.compute = compute;
        node.dirty = false;
        let id = NodeId {
            index,
            generation: node.generation,
        };
        if let Some(owner) = self.owner.get()
            && let Some(owner) = node_mut(&mut nodes, owner)
        {
            owner.owned.push(id);
        }
        id
    }

    fn value(&self, id: NodeId) -> Value {
        match node_ref(&self.nodes.borrow(), id).and_then(|node| node.value.clone()) {
            Some(value) => value,
            None => {
                panic!("coldforge: a signal was used after the island that owned it was disposed")
            }
        }
    }

    fn is_dirty(&self, id: NodeId) -> bool {
        node_ref(&self.nodes.borrow(), id).is_some_and(|node| node.dirty)
    }

    /// Record that the running computation read `id`.
    fn track(&self, id: NodeId) {
        let Some(observer) = self.observer.get() else {
            return;
        };
        let mut nodes = self.nodes.borrow_mut();
        if let Some(source) = node_mut(&mut nodes, id)
            && !source.subscribers.contains(&observer)
        {
            source.subscribers.push(observer);
        }
        if let Some(observer) = node_mut(&mut nodes, observer)
            && !observer.sources.contains(&id)
        {
            observer.sources.push(id);
        }
    }

    /// Queue every live dependent of `id` and run the queue unless it is already running.
    fn notify(&self, id: NodeId) {
        self.mark_subscribers(id);
        self.flush();
    }

    fn mark_subscribers(&self, id: NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        let subscribers = node_ref(&nodes, id)
            .map(|node| node.subscribers.clone())
            .unwrap_or_default();
        let mut queue = self.queue.borrow_mut();
        for subscriber in subscribers {
            if let Some(node) = node_mut(&mut nodes, subscriber)
                && !node.dirty
            {
                node.dirty = true;
                queue.push(Reverse((
                    node.order,
                    subscriber.index,
                    subscriber.generation,
                )));
            }
        }
    }

    fn flush(&self) {
        if self.flushing.replace(true) {
            return;
        }
        loop {
            let next = self.queue.borrow_mut().pop();
            let Some(Reverse((_, index, generation))) = next else {
                break;
            };
            let id = NodeId { index, generation };
            if self.is_dirty(id) {
                self.run(id);
            }
        }
        self.flushing.set(false);
    }

    /// Run a memo or effect: drop what its last run created, forget its old dependencies,
    /// and record new ones while it runs.
    fn run(&self, id: NodeId) {
        let (compute, value, owned, sources, cleanups) = {
            let mut nodes = self.nodes.borrow_mut();
            let Some(node) = node_mut(&mut nodes, id) else {
                return;
            };
            node.dirty = false;
            (
                node.compute.clone(),
                node.value.clone(),
                std::mem::take(&mut node.owned),
                std::mem::take(&mut node.sources),
                std::mem::take(&mut node.cleanups),
            )
        };
        let Some(compute) = compute else {
            return;
        };
        for cleanup in cleanups {
            cleanup();
        }
        for child in owned {
            self.dispose(child);
        }
        {
            let mut nodes = self.nodes.borrow_mut();
            for source in sources {
                if let Some(source) = node_mut(&mut nodes, source) {
                    source.subscribers.retain(|s| *s != id);
                }
            }
        }
        let observer = self.observer.replace(Some(id));
        let owner = self.owner.replace(Some(id));
        let changed = compute.run(value.as_ref());
        self.observer.set(observer);
        self.owner.set(owner);
        if changed {
            self.mark_subscribers(id);
        }
    }

    fn dispose(&self, id: NodeId) {
        let (owned, sources, cleanups) = {
            let mut nodes = self.nodes.borrow_mut();
            let Some(node) = node_mut(&mut nodes, id) else {
                return;
            };
            node.alive = false;
            node.generation = node.generation.wrapping_add(1);
            node.value = None;
            node.compute = None;
            node.dirty = false;
            node.subscribers.clear();
            (
                std::mem::take(&mut node.owned),
                std::mem::take(&mut node.sources),
                std::mem::take(&mut node.cleanups),
            )
        };
        for cleanup in cleanups {
            cleanup();
        }
        {
            let mut nodes = self.nodes.borrow_mut();
            for source in sources {
                if let Some(source) = node_mut(&mut nodes, source) {
                    source.subscribers.retain(|s| *s != id);
                }
            }
        }
        self.free.borrow_mut().push(id.index);
        for child in owned {
            self.dispose(child);
        }
    }
}

fn node_ref(nodes: &[Node], id: NodeId) -> Option<&Node> {
    nodes
        .get(id.index as usize)
        .filter(|node| node.alive && node.generation == id.generation)
}

fn node_mut(nodes: &mut [Node], id: NodeId) -> Option<&mut Node> {
    nodes
        .get_mut(id.index as usize)
        .filter(|node| node.alive && node.generation == id.generation)
}

fn read<T: 'static, R>(value: &Value, f: impl FnOnce(&T) -> R) -> R {
    let value = value.borrow();
    match value.downcast_ref::<T>() {
        Some(value) => f(value),
        None => panic!("coldforge: signal type mismatch"),
    }
}

/// A value that changes over time. Reading it inside a [`memo`], an [`effect`] or a reactive
/// part of `view!` subscribes to it; setting it updates them.
///
/// It is a `Copy` handle: capture it in as many closures as you like.
pub struct Signal<T> {
    id: NodeId,
    _type: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

/// Create a [`Signal`] holding `value`.
pub fn signal<T: 'static>(value: T) -> Signal<T> {
    let value: Value = Rc::new(RefCell::new(Box::new(value)));
    let id = with_runtime(|rt| rt.create(Some(value), None));
    Signal {
        id,
        _type: PhantomData,
        _not_send: PhantomData,
    }
}

impl<T: 'static> Signal<T> {
    /// A clone of the current value.
    #[must_use]
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// Call `f` with the current value.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let value = with_runtime(|rt| {
            rt.track(self.id);
            rt.value(self.id)
        });
        read(&value, f)
    }

    /// Call `f` with the current value without subscribing to it.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let value = with_runtime(|rt| rt.value(self.id));
        read(&value, f)
    }

    /// Replace the value and update everything that reads it.
    pub fn set(&self, value: T) {
        self.update(|current| *current = value);
    }

    /// Change the value in place and update everything that reads it.
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let value = with_runtime(|rt| rt.value(self.id));
        {
            let mut value = value.borrow_mut();
            match value.downcast_mut::<T>() {
                Some(value) => f(value),
                None => panic!("coldforge: signal type mismatch"),
            }
        }
        with_runtime(|rt| rt.notify(self.id));
    }
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Signal<T> {}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signal({})", self.id.index)
    }
}

/// A value computed from signals, recomputed when they change.
///
/// Dependents are only updated when the new value differs from the old one.
pub struct Memo<T> {
    id: NodeId,
    _type: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

struct MemoCompute<T, F> {
    f: F,
    _type: PhantomData<fn() -> T>,
}

impl<T: PartialEq + 'static, F: Fn() -> T> Compute for MemoCompute<T, F> {
    fn run(&self, value: Option<&Value>) -> bool {
        let new = (self.f)();
        let Some(value) = value else {
            return false;
        };
        let mut value = value.borrow_mut();
        if value.downcast_ref::<T>() == Some(&new) {
            return false;
        }
        *value = Box::new(new);
        true
    }
}

/// Create a [`Memo`] from `f`, which runs now and again whenever a signal it reads changes.
pub fn memo<T: PartialEq + 'static>(f: impl Fn() -> T + 'static) -> Memo<T> {
    let compute: Rc<dyn Compute> = Rc::new(MemoCompute {
        f,
        _type: PhantomData,
    });
    // Holds `()` until the first run stores a `T`.
    let value: Value = Rc::new(RefCell::new(Box::new(())));
    let id = with_runtime(|rt| {
        let id = rt.create(Some(value), Some(compute));
        rt.run(id);
        id
    });
    Memo {
        id,
        _type: PhantomData,
        _not_send: PhantomData,
    }
}

impl<T: 'static> Memo<T> {
    /// A clone of the current value.
    #[must_use]
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// Call `f` with the current value.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let value = with_runtime(|rt| {
            // Out of date because a source changed and the queue has not reached it yet.
            if rt.is_dirty(self.id) {
                rt.run(self.id);
            }
            rt.track(self.id);
            rt.value(self.id)
        });
        read(&value, f)
    }
}

impl<T> Clone for Memo<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Memo<T> {}

impl<T> fmt::Debug for Memo<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Memo({})", self.id.index)
    }
}

struct EffectCompute<F> {
    f: RefCell<F>,
}

impl<F: FnMut()> Compute for EffectCompute<F> {
    fn run(&self, _: Option<&Value>) -> bool {
        // An effect that sets a signal it reads would run itself again from inside; the queue
        // defers that run instead, so this borrow is never taken twice.
        if let Ok(mut f) = self.f.try_borrow_mut() {
            f();
        }
        false
    }
}

/// Run `f` now and again whenever a signal or memo it reads changes. Use it to reach outside
/// the island: the DOM, timers, storage.
///
/// On the server, while an island renders, it does nothing.
pub fn effect(f: impl FnMut() + 'static) {
    if coldforge_view::rendering_island() {
        return;
    }
    let compute: Rc<dyn Compute> = Rc::new(EffectCompute { f: RefCell::new(f) });
    with_runtime(|rt| {
        let id = rt.create(None, Some(compute));
        rt.run(id);
    });
}

/// Run `f` without subscribing the current memo or effect to what it reads.
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    let observer = with_runtime(|rt| rt.observer.replace(None));
    let result = f();
    with_runtime(|rt| rt.observer.set(observer));
    result
}

/// Owns the signals, memos and effects created inside [`scope`]; [`dispose`](Self::dispose)
/// frees them all.
#[derive(Debug)]
pub struct Scope {
    id: NodeId,
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}v{}", self.index, self.generation)
    }
}

/// Run `f`, with everything it creates owned by the returned [`Scope`].
pub fn scope<R>(f: impl FnOnce() -> R) -> (R, Scope) {
    let id = with_runtime(|rt| rt.create(None, None));
    let owner = with_runtime(|rt| rt.owner.replace(Some(id)));
    let result = f();
    with_runtime(|rt| rt.owner.set(owner));
    (result, Scope { id })
}

impl Scope {
    /// Free everything created in this scope. Using one of its signals afterwards panics.
    pub fn dispose(self) {
        with_runtime(|rt| rt.dispose(self.id));
    }

    /// Run `f` with what it creates owned by this scope, wherever it is called from.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn within<R>(&self, f: impl FnOnce() -> R) -> R {
        let owner = with_runtime(|rt| rt.owner.replace(Some(self.id)));
        let result = f();
        with_runtime(|rt| rt.owner.set(owner));
        result
    }
}

/// Whether something owns the code running now: an effect's run, or [`scope`].
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn has_owner() -> bool {
    with_runtime(|rt| rt.owner.get().is_some())
}

/// Run `f` when the effect running now runs again, or when the scope or effect that owns the
/// code running now is disposed. Use it to undo what an effect set up: a timer, a listener.
///
/// Returns `false`, and drops `f` without running it, when nothing owns the code running now
/// (outside any effect or scope).
pub fn on_cleanup(f: impl FnOnce() + 'static) -> bool {
    with_runtime(|rt| {
        let Some(owner) = rt.owner.get() else {
            return false;
        };
        let mut nodes = rt.nodes.borrow_mut();
        let Some(node) = node_mut(&mut nodes, owner) else {
            return false;
        };
        node.cleanups.push(Box::new(f));
        true
    })
}

/// How many signals, memos, effects and scopes are alive on this thread. For tests.
#[doc(hidden)]
#[must_use]
pub fn live_nodes() -> usize {
    with_runtime(|rt| rt.nodes.borrow().iter().filter(|n| n.alive).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanups_run_before_a_rerun_and_on_dispose() {
        let count = signal(0);
        let log = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&log);
        let ((), scope) = scope(move || {
            effect(move || {
                let n = count.get();
                let seen = Rc::clone(&seen);
                assert!(on_cleanup(move || seen.borrow_mut().push(n)));
            });
        });
        count.set(1);
        assert_eq!(*log.borrow(), [0]);
        scope.dispose();
        assert_eq!(*log.borrow(), [0, 1]);
        count.set(2);
        assert_eq!(
            *log.borrow(),
            [0, 1],
            "a disposed effect cleans up once and stops"
        );
    }

    #[test]
    fn a_cleanup_with_no_owner_is_dropped() {
        assert!(!on_cleanup(|| panic!("never runs")));
    }

    #[test]
    fn within_makes_a_scope_own_what_is_created_elsewhere() {
        let before = live_nodes();
        let (list, outer) = scope(|| scope(|| ()).1);
        let flag = signal(0);
        effect(move || {
            let _ = flag.get();
            // Created during the effect's run but owned by `list`, so a rerun keeps it.
            let ((), _item) = list.within(|| {
                scope(|| {
                    let _ = signal(1);
                })
            });
        });
        let after_first = live_nodes();
        flag.set(1);
        assert_eq!(
            live_nodes(),
            after_first + 2,
            "the first run's item survives the rerun"
        );
        outer.dispose();
        assert_eq!(
            live_nodes(),
            before + 2,
            "disposing the list's owner frees the list and its items: `flag` and the effect remain"
        );
    }

    #[test]
    fn signals_get_set_and_update() {
        let count = signal(1);
        assert_eq!(count.get(), 1);
        count.set(2);
        count.update(|n| *n *= 10);
        assert_eq!(count.get(), 20);
        let name = signal(String::from("a"));
        name.update(|s| s.push('b'));
        assert_eq!(name.with(String::len), 2);
    }

    #[test]
    fn effects_rerun_when_what_they_read_changes() {
        let count = signal(0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        effect(move || log.borrow_mut().push(count.get()));
        count.set(1);
        count.set(2);
        assert_eq!(*seen.borrow(), [0, 1, 2]);
    }

    #[test]
    fn memos_only_wake_dependents_when_they_change() {
        let count = signal(1);
        let even = memo(move || count.get() % 2 == 0);
        let runs = Rc::new(Cell::new(0));
        let counter = Rc::clone(&runs);
        effect(move || {
            let _ = even.get();
            counter.set(counter.get() + 1);
        });
        assert_eq!(runs.get(), 1);
        count.set(3); // still odd
        assert_eq!(runs.get(), 1);
        count.set(4);
        assert_eq!(runs.get(), 2);
        assert!(even.get());
    }

    #[test]
    fn diamond_runs_the_effect_once_with_fresh_values() {
        let a = signal(1);
        let double = memo(move || a.get() * 2);
        let triple = memo(move || a.get() * 3);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        effect(move || log.borrow_mut().push((double.get(), triple.get())));
        a.set(2);
        assert_eq!(*seen.borrow(), [(2, 3), (4, 6)]);
    }

    #[test]
    fn an_effect_created_before_a_memo_still_sees_it_fresh() {
        let a = signal(1);
        let late: Rc<Cell<Option<Memo<i32>>>> = Rc::new(Cell::new(None));
        let slot = Rc::clone(&late);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        effect(move || {
            let value = a.get();
            if let Some(memo) = slot.get() {
                log.borrow_mut().push((value, memo.get()));
            }
        });
        late.set(Some(memo(move || a.get() + 100)));
        a.set(2); // the effect runs first in creation order; the memo must not be stale
        assert_eq!(*seen.borrow(), [(2, 102)]);
    }

    #[test]
    fn dependencies_follow_the_last_run() {
        let flag = signal(true);
        let a = signal(1);
        let b = signal(10);
        let runs = Rc::new(Cell::new(0));
        let counter = Rc::clone(&runs);
        effect(move || {
            let _ = if flag.get() { a.get() } else { b.get() };
            counter.set(counter.get() + 1);
        });
        flag.set(false);
        assert_eq!(runs.get(), 2);
        a.set(2); // no longer read
        assert_eq!(runs.get(), 2);
        b.set(11);
        assert_eq!(runs.get(), 3);
    }

    #[test]
    fn setting_a_signal_inside_an_effect_is_queued() {
        let source = signal(1);
        let mirror = signal(0);
        effect(move || mirror.set(source.get() * 2));
        assert_eq!(mirror.get(), 2);
        source.set(5);
        assert_eq!(mirror.get(), 10);
    }

    #[test]
    fn untrack_reads_without_subscribing() {
        let a = signal(1);
        let runs = Rc::new(Cell::new(0));
        let counter = Rc::clone(&runs);
        effect(move || {
            let _ = untrack(|| a.get());
            counter.set(counter.get() + 1);
        });
        a.set(2);
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn disposing_a_scope_frees_everything_in_it() {
        let before = live_nodes();
        let ((), scope) = scope(|| {
            let a = signal(1);
            let double = memo(move || a.get() * 2);
            effect(move || {
                let _ = double.get();
                let _inner = signal(0);
            });
        });
        assert!(live_nodes() > before);
        scope.dispose();
        assert_eq!(live_nodes(), before);
    }

    #[test]
    fn rerunning_an_effect_frees_what_its_last_run_created() {
        let a = signal(0);
        effect(move || {
            let _ = a.get();
            let _scratch = signal(String::new());
        });
        let after_first = live_nodes();
        a.set(1);
        a.set(2);
        assert_eq!(live_nodes(), after_first);
    }

    #[test]
    fn effects_do_nothing_while_the_server_renders_an_island() {
        let ran = Rc::new(Cell::new(false));
        let flag = Rc::clone(&ran);
        {
            let _island = coldforge_view::enter_island();
            effect(move || flag.set(true));
        }
        assert!(!ran.get());
    }

    #[test]
    #[should_panic(expected = "after the island that owned it was disposed")]
    fn using_a_disposed_signal_panics() {
        let (count, scope) = scope(|| signal(1));
        scope.dispose();
        let _ = count.get();
    }
}
