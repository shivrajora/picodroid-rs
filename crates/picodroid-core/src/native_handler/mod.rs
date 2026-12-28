// SPDX-License-Identifier: GPL-3.0-only
use crate::shrink_names::{c, ch, mh};
use pico_jvm::types::MonitorKey;
use pico_jvm::{
    types::{JvmError, Value},
    NativeContext, NativeKey, NativeMethodHandler,
};

mod app_services;
mod concurrent;
mod graphics;
mod io;
// Board-gated by the `has_json` board.toml key, like `net` by `has_network`.
#[cfg(has_json)]
mod json;
// Board-gated by the `has_protobuf` board.toml key, the same shape.
#[cfg(has_protobuf)]
mod protobuf;
// Tones on the board's buzzer, behind board.toml's `[audio]` section. The SDK
// classes ship on every board, so a board with no output answers through the
// stub rather than leaving the natives unresolved — as `net`/`net_stub` do.
#[cfg(has_audio)]
mod media;
#[cfg(not(has_audio))]
mod media_stub;
#[cfg(has_network)]
mod net;
#[cfg(not(has_network))]
mod net_stub;
// `WifiManager` without a WiFi link: shared by `net_stub` and by a network
// board whose link is something else.
pub(crate) mod os;
mod pio;
pub(crate) mod res;
#[cfg(not(test))]
mod sensors;
mod threads;
#[cfg(not(network_link_wifi))]
mod wifi_stub;

mod class_registry;
mod dispatch_memo;
pub use class_registry::PICODROID_NATIVE_CLASSES;
pub use dispatch_memo::next_app_generation;

pub mod state;
pub use state::{PendingActivityOp, PendingOp, PendingServiceOp};

pub struct PicodroidNativeHandler {
    /// Resettable counters exposed to Java via Runtime.gcTimeNanos() etc.
    gc_time_ns: u64,
    gc_count: u32,
    gc_freed: u32,
    /// Cumulative counters (never reset) for sim summary output.
    total_gc_time_ns: u64,
    total_gc_count: u32,
    total_gc_freed: u32,
    /// Live-bytes high-water mark exposed to Java via `Runtime.peakMemory()`.
    /// Updated from `report_gc` (pre-sweep sample, catches GC-trigger peaks)
    /// and from each `Runtime.usedMemory()` call. Reset via `resetPeakMemory()`.
    peak_used: u32,
    /// Active Activity stack — top is at `len - 1`. Empty before the first
    /// `startActivity` and after the last `finish()`.
    activity_stack: state::ActivityStack,
    /// Pending Activity / Service ops queued by Java in FIFO order, drained
    /// by [`crate::lifecycle`] between frames. A typical Activity onCreate
    /// that does both `startService` and `bindService` queues two ops;
    /// excess ops past [`MAX_PENDING_OPS`] are silently dropped (logged).
    pending_ops: state::PendingOpQueue,
    /// Which sub-dispatcher served each `(class, method)` seen so far, so a
    /// repeat call skips the chain walk (`dispatch_memo.rs`).
    memo: dispatch_memo::DispatchMemo,
}

/// Required now that the type is public API of a library rather than
/// internal to a binary — `clippy::new_without_default` only fires for
/// public items, so the extraction is what surfaced it. Delegates to
/// [`PicodroidNativeHandler::new`]; there is no second way to build one.
impl Default for PicodroidNativeHandler {
    fn default() -> Self {
        Self::new()
    }
}

// ── Cross-executor handler roots ────────────────────────────────────────────
// Every `Thread.start` child (and each bg-pool worker) builds its own
// handler, but all executors share one heap. A GC triggered in one executor
// previously rooted only ITS handler's Activity stack and pending ops — a
// network-thread GC while the main task idled between executes could not
// see the UI's Activity stack at all and swept anything reachable only from
// it. Registry of every live handler, walked by `gc_visit_roots` so any
// collector sees the union of all handlers' roots.
//
// Raw pointers under the same contract as `GcState::parked_frames`: the
// collector walks this registry inside an `AtomicSection` (scheduler
// suspended), so no owner can be mid-`execute`-teardown while it is read, and
// register/deregister below take the same guard so the `Vec` can never be
// reallocated under a reader. The older justification — core-0 pinning plus
// time slicing off — was falsified by the SMP kernel's equal-priority wake
// yield (see `pico_jvm::atomic_section`).
static mut HANDLER_ROOTS: alloc::vec::Vec<*const PicodroidNativeHandler> = alloc::vec::Vec::new();

fn handler_registry() -> &'static mut alloc::vec::Vec<*const PicodroidNativeHandler> {
    // `&raw mut` then deref: forming the reference directly trips the
    // `static_mut_refs` lint (see events.rs / handle_table.rs). Bound to a
    // local first so clippy's `deref_addrof` doesn't misread the idiom.
    let ptr = &raw mut HANDLER_ROOTS;
    // SAFETY: every mutation and every walk of the registry happens inside
    // an `AtomicSection` (see the HANDLER_ROOTS docs).
    unsafe { &mut *ptr }
}

/// RAII registration of a handler for cross-executor GC root visibility.
/// Create it right after the handler lands at its final address; the
/// registration drops with the executor on every exit path, error included.
pub struct HandlerRootGuard(*const PicodroidNativeHandler);

impl HandlerRootGuard {
    pub fn new(handler: &PicodroidNativeHandler) -> Self {
        let ptr: *const PicodroidNativeHandler = handler;
        let _atomic = pico_jvm::atomic_section::AtomicSection::enter();
        handler_registry().push(ptr);
        Self(ptr)
    }
}

impl Drop for HandlerRootGuard {
    fn drop(&mut self) {
        let _atomic = pico_jvm::atomic_section::AtomicSection::enter();
        let reg = handler_registry();
        if let Some(i) = reg.iter().rposition(|&p| p == self.0) {
            reg.remove(i);
        }
    }
}

/// Throw `class` with `msg` from a native: what `net::helpers` does for the
/// network natives, spelled here because that module is board-gated.
pub(super) fn throw_exception(
    ctx: &mut NativeContext<'_>,
    class: &'static str,
    msg: &str,
) -> JvmError {
    match ctx.objects.alloc(class) {
        Some(idx) => {
            if let Some(midx) = ctx.strings.intern_dyn(msg.as_bytes()) {
                let _ = ctx.objects.register_exception_message(idx, midx);
            }
            JvmError::Exception(idx)
        }
        None => JvmError::StackOverflow,
    }
}

/// The pending-op queue is full: the transition the app just asked for
/// would be dropped. Android has no such limit, so the closest honest
/// answer is an exception the app can see, with the board.toml knob that
/// lifts it in the message.
pub(super) const QUEUE_FULL: &str =
    "too many pending Activity/Service transitions in one frame (raise [jvm] pending_op_queue)";

pub(super) fn queue_full(ctx: &mut NativeContext<'_>) -> JvmError {
    throw_exception(ctx, c::java_lang_IllegalStateException, QUEUE_FULL)
}

/// Record a cross-package launch for the supervisor; `false` when the
/// package is not installed. A single-app board has nothing to launch.
#[cfg(has_multi_app)]
fn request_package_launch(package: &str) -> bool {
    crate::packages::request_launch(package).is_ok()
}

#[cfg(not(has_multi_app))]
fn request_package_launch(_package: &str) -> bool {
    false
}

impl PicodroidNativeHandler {
    /// The main JVM task's handler.
    pub fn new() -> Self {
        Self::with_memo_rows(dispatch_memo::MAIN_ROWS)
    }

    /// A Java thread's or a pool worker's handler: the same handler with a
    /// dispatch memo a quarter the size (`dispatch_memo::WORKER_ROWS`).
    pub fn for_worker() -> Self {
        Self::with_memo_rows(dispatch_memo::WORKER_ROWS)
    }

    fn with_memo_rows(rows: usize) -> Self {
        Self {
            gc_time_ns: 0,
            gc_count: 0,
            gc_freed: 0,
            total_gc_time_ns: 0,
            total_gc_count: 0,
            total_gc_freed: 0,
            peak_used: 0,
            activity_stack: state::ActivityStack::new(),
            pending_ops: state::PendingOpQueue::new(),
            memo: dispatch_memo::DispatchMemo::new(rows),
        }
    }

    /// One link of the dispatch chain, by position. The order is the one
    /// the chain always had; `MODULES` is the whole of it.
    fn dispatch_module(
        &mut self,
        module: u8,
        key: NativeKey,
        ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        match module {
            0 => pio::dispatch(key, ctx),
            1 => os::dispatch(key, ctx),
            2 => res::dispatch(key, ctx),
            3 => threads::dispatch(key, ctx),
            4 => concurrent::dispatch(key, ctx),
            5 => graphics::dispatch(key, ctx),
            6 => io::dispatch(key, ctx),
            #[cfg(has_json)]
            7 => json::dispatch(key, ctx),
            #[cfg(not(has_json))]
            7 => None,
            #[cfg(has_audio)]
            8 => media::dispatch(key, ctx),
            #[cfg(not(has_audio))]
            8 => media_stub::dispatch(key, ctx),
            #[cfg(has_network)]
            9 => net::dispatch(key, ctx),
            #[cfg(not(has_network))]
            9 => net_stub::dispatch(key, ctx),
            #[cfg(not(test))]
            10 => sensors::dispatch(key, ctx),
            #[cfg(test)]
            10 => None,
            // Service / notification dispatch — needs `self` for the
            // pending-op queue, so it lives outside the module-style
            // sub-dispatchers above.
            11 => app_services::dispatch(self, key, ctx),
            #[cfg(has_protobuf)]
            12 => protobuf::dispatch(key, ctx),
            #[cfg(not(has_protobuf))]
            12 => None,
            // Arms that need access to `self` stay in the handler itself.
            _ => self.dispatch_own(key, ctx),
        }
    }

    /// The chain's length: modules `0..MODULES` in order, the handler's
    /// own arms last.
    const MODULES: u8 = 14;

    /// Append `op` to the pending queue. Returns `true` on success; `false`
    /// (with a log) if the queue is full — apps shouldn't be queueing more
    /// than [`MAX_PENDING_OPS`] transitions per frame. Native arms turn a
    /// `false` into [`QUEUE_FULL`]: a dropped `finish()` or `stopService()`
    /// is otherwise an app that silently never ends (QA 2026-09-13).
    pub fn enqueue_op(&mut self, op: PendingOp) -> bool {
        let ok = self.pending_ops.enqueue(op);
        if !ok {
            // Every call site (startActivity/finish/start/stop/bind/unbind)
            // discards the bool, so an overflow — e.g. issuing dozens of
            // service ops from one callback against the 8-deep default
            // queue — was completely silent (bugbash F16).
            crate::pd_warn!("pending-op queue full, op dropped");
        }
        ok
    }

    /// Pop the oldest ready pending op (FIFO). Returns `None` when nothing
    /// is ready; a `Connected` queued during the current drain is not, see
    /// [`release_held_ops`](Self::release_held_ops).
    pub fn take_next_pending_op(&mut self) -> Option<PendingOp> {
        self.pending_ops.take_next()
    }

    /// Root a component [`crate::lifecycle::instantiate_component`] just
    /// allocated until the next [`take_next_pending_op`](Self::take_next_pending_op),
    /// by which time it is on the Activity stack or in the Service registry.
    pub fn hold_component(&mut self, obj_ref: u16) {
        if !self.pending_ops.hold_component(obj_ref) {
            crate::pd_warn!("in-flight component roots full: {} unrooted", obj_ref);
        }
    }

    /// Start a drain: a `Connected` a previous drain queued becomes ready.
    /// See `PendingServiceOp::Connected`.
    pub fn release_held_ops(&mut self) {
        self.pending_ops.release_held();
    }

    /// Queue `op` ahead of everything pending; the bind's `Connected` goes
    /// here. Returns `false` (with a log) if the queue is full.
    pub fn enqueue_op_front(&mut self, op: PendingOp) -> bool {
        let ok = self.pending_ops.enqueue_front(op);
        if !ok {
            crate::pd_warn!("pending-op queue full, op dropped");
        }
        ok
    }

    /// True if an Activity transition (startActivity / finish) is queued but
    /// not yet applied. The key dispatcher stops feeding input to a departing
    /// Activity once it has launched or finished within the frame.
    pub fn has_pending_activity_transition(&self) -> bool {
        self.pending_ops.has_pending_activity()
    }

    /// True if a start of the Service `class_name` is queued but not applied.
    pub fn has_pending_service_start(&self, class_name: &str) -> bool {
        self.pending_ops.has_pending_service_start(class_name)
    }

    /// True if this app is leaving for another package in this frame. An
    /// alarm due at the same moment stays armed rather than pushing onto a
    /// stack that is about to be torn down.
    #[cfg(has_multi_app)]
    pub fn has_pending_launch(&self) -> bool {
        self.pending_ops.has_pending_launch()
    }

    /// Top of the activity stack as `(obj_ref, class_name)`, or `None` when
    /// the stack is empty.
    pub fn current_activity(&self) -> Option<(u16, &'static str)> {
        self.activity_stack.current()
    }

    /// Push an Activity entry onto the stack. Returns `false` and silently
    /// drops the push if the stack is full — apps can't sensibly recover
    /// from a 9-deep nav stack on an MCU, so we'd rather fail soft than
    /// thread a Result through `dispatch`.
    pub fn push_activity(
        &mut self,
        obj_ref: u16,
        class_name: &'static str,
        intent_ref: Option<u16>,
        request_code: Option<i32>,
        caller: u16,
    ) -> bool {
        self.activity_stack
            .push(obj_ref, class_name, intent_ref, request_code, caller)
    }

    /// `Activity.setResult` — record the result on the calling Activity's
    /// stack entry, delivered to its launcher's `onActivityResult` on pop.
    pub fn set_activity_result(&mut self, obj_ref: u16, code: i32, intent_ref: Option<u16>) {
        self.activity_stack.set_result(obj_ref, code, intent_ref);
    }

    /// Shared body of `startActivity` / `startActivityForResult`: resolve the
    /// Intent's target and enqueue the transition. `args[1]` is the Intent
    /// ObjectRef.
    ///
    /// A package target (`Intent.setPackage`) that is not the running
    /// package leaves this app for that one (multi-app M2): the target goes
    /// to `packages::request_launch`, and a `Launch` op makes the lifecycle
    /// loop tear this app down; a package that is not installed throws
    /// `ActivityNotFoundException`. Otherwise the class target is pushed
    /// with the result-launch metadata.
    fn enqueue_activity_push(
        &mut self,
        ctx: &mut NativeContext<'_>,
        request_code: Option<i32>,
        caller: u16,
    ) -> Result<Option<Value>, JvmError> {
        let Some(Value::ObjectRef(intent_ref)) = ctx.args.get(1) else {
            return Ok(None);
        };
        let intent_ref = *intent_ref;
        let package_launch = match ctx
            .objects
            .get_field(intent_ref, crate::graphics::fields::intent::PACKAGE)
        {
            Some(Value::Reference(idx)) => match ctx.strings.resolve(idx) {
                Some(p) if !p.is_empty() && Some(p) != crate::packages::running() => {
                    Some(request_package_launch(p))
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(requested) = package_launch {
            return if requested {
                if !self.enqueue_op(PendingOp::Activity(PendingActivityOp::Launch)) {
                    return Err(queue_full(ctx));
                }
                Ok(None)
            } else {
                Err(throw_exception(
                    ctx,
                    c::picodroid_content_ActivityNotFoundException,
                    "package not installed",
                ))
            };
        }
        if let Some(Value::Reference(name_idx)) = ctx.objects.get_field(
            intent_ref,
            crate::graphics::fields::intent::TARGET_CLASS_NAME,
        ) {
            if let Some(class_name) = ctx.strings.resolve(name_idx) {
                // targetClassName is `Class.getName().replace('.', '/')` — a
                // runtime dynamic String the GC can free — so canonicalize to
                // the loaded class file's Flash-backed name before storing it
                // in the enqueued op, rather than transmuting to `&'static`.
                match ctx.canonical_class_name(class_name) {
                    Some(static_name) => {
                        let queued =
                            self.enqueue_op(PendingOp::Activity(PendingActivityOp::Push {
                                class_name: static_name,
                                intent_ref: Some(intent_ref),
                                request_code,
                                caller,
                            }));
                        if !queued {
                            return Err(queue_full(ctx));
                        }
                    }
                    // Nothing is loaded under that name. Worth a word: an
                    // alarm set before an upgrade that renamed the Activity
                    // arrives here, and silence would make it look dropped.
                    None => crate::pd_warn!("startActivity: no class named {}", class_name),
                }
            }
        }
        Ok(None)
    }

    /// The top Activity's pending-result tuple `(request_code, caller token,
    /// result_code, result_intent_ref)`, or `None` when it wasn't launched
    /// for-result. Read by `handle_pop_op` before popping.
    pub fn top_activity_result(&self) -> Option<(i32, u16, i32, Option<u16>)> {
        self.activity_stack.top_result()
    }

    /// Pop the top activity off the stack. Returns the popped entry, or
    /// `None` if the stack was already empty. The third tuple element is
    /// the saved content-view handle (`0` if none); callers that own
    /// teardown must `g.delete` it to free the view tree.
    pub fn pop_activity(&mut self) -> Option<(u16, &'static str, i32)> {
        self.activity_stack.pop()
    }

    /// `recreate()`: the top entry now belongs to `new_ref`, a new instance
    /// of the same Activity class.
    pub fn replace_top_activity(&mut self, new_ref: u16) {
        self.activity_stack.replace_top(new_ref);
    }

    /// Root (`Some`) or drop (`None`) the top entry's saved-state Bundle.
    pub fn set_top_saved_state(&mut self, bundle_ref: Option<u16>) {
        self.activity_stack.set_top_saved_state(bundle_ref);
    }

    /// The top entry's saved-state Bundle: `Some` mid-recreate, and on a
    /// reclaimed entry that was just uncovered.
    pub fn top_saved_state(&self) -> Option<u16> {
        self.activity_stack.top_saved_state()
    }

    /// Entries on the stack, reclaimed ones included.
    pub fn activity_depth(&self) -> usize {
        self.activity_stack.depth()
    }

    /// Stack-entry token of the top Activity (0 = empty stack): what a
    /// for-result launch records as its caller.
    pub fn top_activity_token(&self) -> u16 {
        self.activity_stack.top_token()
    }

    /// True when the top entry's instance was reclaimed while covered and
    /// has not been re-created yet.
    pub fn top_activity_destroyed(&self) -> bool {
        self.activity_stack.top_destroyed()
    }

    /// The covered, still-live entry at `index` (0 = bottom): `(obj_ref,
    /// class_name, parked root handle)`.
    pub fn covered_activity(&self, index: usize) -> Option<(u16, &'static str, i32)> {
        self.activity_stack.covered(index)
    }

    /// Root (`Some`) or drop (`None`) the saved-state Bundle of the entry at
    /// `index`.
    pub fn set_saved_state_at(&mut self, index: usize, bundle_ref: Option<u16>) {
        self.activity_stack.set_saved_state_at(index, bundle_ref);
    }

    /// The instance of the covered entry at `index` has been destroyed.
    pub fn mark_activity_destroyed(&mut self, index: usize) {
        self.activity_stack.mark_destroyed(index);
    }

    /// Root (`Some`) or drop (`None`) a result Intent that has to outlive
    /// the re-creation of the caller it is for.
    pub fn set_delivery_intent(&mut self, intent_ref: Option<u16>) {
        self.activity_stack.set_delivery_intent(intent_ref);
    }

    /// Saved content-view handle of the top entry, or `0` if the stack
    /// is empty / the top Activity has not yet called `setContentView`.
    pub fn current_root_handle(&self) -> i32 {
        self.activity_stack.current_root_handle()
    }

    /// Set the saved content-view handle on the top entry. No-op when the
    /// stack is empty.
    pub fn set_current_root_handle(&mut self, h: i32) {
        self.activity_stack.set_current_root_handle(h);
    }

    /// Returns cumulative (gc_time_ns, gc_count, gc_freed) for the entire run.
    pub fn gc_stats(&self) -> (u64, u32, u32) {
        (
            self.total_gc_time_ns,
            self.total_gc_count,
            self.total_gc_freed,
        )
    }
}

impl PicodroidNativeHandler {
    /// This handler's own GC roots: the Activity stack (instances, launch
    /// Intents, pending result Intents) and queued pending ops. Factored out
    /// of `gc_visit_roots` so the cross-executor registry walk can visit
    /// every live handler's roots, not just the collector's own.
    fn visit_own_roots(&self, visit: &mut dyn FnMut(Value)) {
        // Activity stack: every entry holds the Activity instance whose
        // lifecycle methods are about to be invoked. Without rooting these,
        // GC during a quiet frame (between `onResume` and the next callback)
        // sweeps the Activity out from under us.
        for (obj_ref, _class) in self.activity_stack.iter() {
            visit(Value::ObjectRef(obj_ref));
        }
        // ...and each entry's retained launch Intent, which backs
        // Activity.getIntent() for the entry's whole lifetime.
        for intent_ref in self.activity_stack.iter_intents() {
            visit(Value::ObjectRef(intent_ref));
        }
        // ...and any pending setResult Intent, which must survive until it is
        // delivered to the caller's onActivityResult on pop.
        for intent_ref in self.activity_stack.iter_result_intents() {
            visit(Value::ObjectRef(intent_ref));
        }
        // ...and the saved-state Bundle of an entry that is mid-recreate or
        // reclaimed.
        for bundle_ref in self.activity_stack.iter_saved_states() {
            visit(Value::ObjectRef(bundle_ref));
        }
        // ...and a result Intent waiting for its caller to be re-created.
        if let Some(intent_ref) = self.activity_stack.delivery_intent() {
            visit(Value::ObjectRef(intent_ref));
        }
        // Pending ops: the Service `intent` / `conn` / `owner_activity`
        // references and the Activity Push `intent_ref` must survive until
        // [`take_next_pending_op`] runs the op.
        self.pending_ops
            .visit_object_refs(&mut |r| visit(Value::ObjectRef(r)));
    }
}

impl PicodroidNativeHandler {
    /// The handler's own arms: the ones that need `self`, and the
    /// any-receiver Activity natives.
    fn dispatch_own(
        &mut self,
        key: NativeKey,
        ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        // Arms that need access to `self` stay here.
        use crate::util::log::{self, LogLevel};
        match (key.class, key.method) {
            (ch::picodroid_util_Log, mh::v) => {
                Some(log::log(LogLevel::Verbose, ctx.args, ctx.strings))
            }
            (ch::picodroid_util_Log, mh::d) => {
                Some(log::log(LogLevel::Debug, ctx.args, ctx.strings))
            }
            (ch::picodroid_util_Log, mh::i) => {
                Some(log::log(LogLevel::Info, ctx.args, ctx.strings))
            }
            (ch::picodroid_util_Log, mh::w) => {
                Some(log::log(LogLevel::Warn, ctx.args, ctx.strings))
            }
            (ch::picodroid_util_Log, mh::e) => {
                Some(log::log(LogLevel::Error, ctx.args, ctx.strings))
            }
            (ch::picodroid_os_Runtime, mh::gcTimeNanos) => {
                Some(Ok(Some(Value::Long(self.gc_time_ns as i64))))
            }
            (ch::picodroid_os_Runtime, mh::gcCount) => {
                Some(Ok(Some(Value::Int(self.gc_count as i32))))
            }
            (ch::picodroid_os_Runtime, mh::gcFreed) => {
                Some(Ok(Some(Value::Int(self.gc_freed as i32))))
            }
            (ch::picodroid_os_Runtime, mh::resetGcStats) => {
                self.gc_time_ns = 0;
                self.gc_count = 0;
                self.gc_freed = 0;
                Some(Ok(None))
            }
            (ch::picodroid_os_Runtime, mh::usedMemory) => {
                let used =
                    ctx.objects.live_bytes() + ctx.arrays.live_bytes() + ctx.strings.live_bytes();
                let used32 = used.min(u32::MAX as usize) as u32;
                if used32 > self.peak_used {
                    self.peak_used = used32;
                }
                Some(Ok(Some(Value::Long(used as i64))))
            }
            (ch::picodroid_os_Runtime, mh::peakMemory) => {
                Some(Ok(Some(Value::Long(self.peak_used as i64))))
            }
            (ch::picodroid_os_Runtime, mh::resetPeakMemory) => {
                let used =
                    ctx.objects.live_bytes() + ctx.arrays.live_bytes() + ctx.strings.live_bytes();
                self.peak_used = used.min(u32::MAX as usize) as u32;
                Some(Ok(None))
            }
            // ── Application / Activity navigation ───────────────────────
            // Match any class name: invokevirtual dispatches with the runtime
            // subclass name (e.g. "displaydemo/DisplayDemoApp"), not the declaring
            // class "picodroid/app/Application".
            (_, mh::startActivity) => Some(self.enqueue_activity_push(ctx, None, 0)),
            (_, mh::startActivityForResult) => {
                // args[0] = this (Activity), args[1] = Intent, args[2] = int requestCode.
                // The receiver is the caller that will get onActivityResult,
                // recorded as its stack entry's token: the instance may be
                // reclaimed and re-created before the result comes back.
                let caller = match ctx.args.first() {
                    Some(Value::ObjectRef(r)) => self.activity_stack.token_of(*r),
                    _ => 0,
                };
                let request_code = match ctx.args.get(2) {
                    Some(Value::Int(c)) => *c,
                    _ => 0,
                };
                Some(self.enqueue_activity_push(ctx, Some(request_code), caller))
            }
            (_, mh::setResult) => {
                // args[0] = this (Activity), args[1] = int resultCode,
                // optional args[2] = Intent. Recorded on the caller's stack
                // entry, delivered to its launcher on finish.
                if let Some(Value::ObjectRef(obj)) = ctx.args.first() {
                    let code = match ctx.args.get(1) {
                        Some(Value::Int(c)) => *c,
                        _ => 0,
                    };
                    let intent_ref = match ctx.args.get(2) {
                        Some(Value::ObjectRef(r)) => Some(*r),
                        _ => None,
                    };
                    self.set_activity_result(*obj, code, intent_ref);
                }
                Some(Ok(None))
            }
            // `Activity.finish()` — request a pop. The handler doesn't
            // validate that the caller is actually the current top: even if
            // a paused Activity calls finish, a single Pop op still pops
            // exactly the top, and that's the documented Android behavior
            // ("a paused Activity finishing itself" doesn't happen unless
            // the app is misbehaving anyway).
            (_, mh::nativeGetIntent) => {
                // args[0] = this (an Activity). Returns the Intent retained on
                // the stack entry at push time, or null for the boot Activity,
                // for which `Activity.getIntent` makes the launcher's.
                let intent = match ctx.args.first() {
                    Some(Value::ObjectRef(obj)) => self.activity_stack.intent_of(*obj),
                    _ => None,
                };
                Some(Ok(Some(match intent {
                    Some(r) => Value::ObjectRef(r),
                    None => Value::Null,
                })))
            }
            (_, mh::finish) => {
                // args[0] = this. Android's finish() is idempotent per
                // Activity (mFinished) and a no-op on one already destroyed;
                // without these guards `finish(); finish();` queued two Pops
                // and the drain loop popped the caller and its parent.
                let this = match ctx.args.first() {
                    Some(Value::ObjectRef(o)) => *o,
                    _ => 0,
                };
                if !self.activity_stack.iter().any(|(r, _)| r == this) {
                    crate::pd_warn!("finish() on an Activity that is not on the stack; ignored");
                    return Some(Ok(None));
                }
                if !self.pending_ops.has_pending_pop_for(this)
                    && !self.enqueue_op(PendingOp::Activity(PendingActivityOp::Pop {
                        finishing: this,
                    }))
                {
                    return Some(Err(queue_full(ctx)));
                }
                Some(Ok(None))
            }
            // The options menu (app-portability K9): whether the resumed
            // Activity has one, for the touch boards' menu control; and
            // whether the focused view takes a long press itself, which
            // keeps a held SELECT from opening the menu over it.
            (_, mh::nativeSetOptionsMenuAvailable) => {
                // Static: args[0] = boolean.
                let on = matches!(ctx.args.first(), Some(Value::Int(v)) if *v != 0);
                crate::graphics::lvgl::menu_button::set_available(on);
                Some(Ok(None))
            }
            (_, mh::nativeFocusTakesLongPress) => Some(Ok(Some(Value::Int(i32::from(
                crate::graphics::lvgl::focused_view_takes_long_press(ctx.objects),
            ))))),
            (_, mh::nativeGetLabel) => {
                // Static: args[0] = the Activity's class name. The title it
                // starts with: its manifest label, else the app's.
                let label = match ctx.args.first() {
                    Some(Value::Reference(idx)) => ctx
                        .strings
                        .resolve(*idx)
                        .and_then(crate::resources::activity_label),
                    _ => None,
                };
                Some(match label {
                    Some(text) => match ctx.strings.intern_dyn(text.as_bytes()) {
                        Some(idx) => Ok(Some(Value::Reference(idx))),
                        None => Err(JvmError::StackOverflow),
                    },
                    None => Ok(Some(Value::Null)),
                })
            }
            (_, mh::nativeSetTurnScreenOn) => {
                // args[0] = this, args[1] = boolean. An Activity that must
                // be seen (an alarm ringing) wakes a dozing display at once
                // (power.rs); false asks nothing.
                if matches!(ctx.args.get(1), Some(Value::Int(on)) if *on != 0) {
                    crate::power::request_wake();
                }
                Some(Ok(None))
            }
            (_, mh::recreate) => {
                // args[0] = this. Same shape as finish(): one queued op per
                // Activity, and an Activity off the stack is ignored.
                let this = match ctx.args.first() {
                    Some(Value::ObjectRef(o)) => *o,
                    _ => 0,
                };
                if !self.activity_stack.iter().any(|(r, _)| r == this) {
                    crate::pd_warn!("recreate() on an Activity that is not on the stack; ignored");
                    return Some(Ok(None));
                }
                if !self.pending_ops.has_pending_recreate_for(this)
                    && !self.enqueue_op(PendingOp::Activity(PendingActivityOp::Recreate {
                        target: this,
                    }))
                {
                    return Some(Err(queue_full(ctx)));
                }
                Some(Ok(None))
            }
            _ => None,
        }
    }
}

impl NativeMethodHandler for PicodroidNativeHandler {
    fn clock_nanos(&self) -> u64 {
        crate::hal::system_clock::elapsed_realtime_nanos() as u64
    }

    fn native_class_names(&self) -> &'static [&'static str] {
        PICODROID_NATIVE_CLASSES
    }

    fn gc_visit_roots(&self, visit: &mut dyn FnMut(Value)) {
        // This handler's own stacks/ops — valid even if its executor never
        // created a HandlerRootGuard.
        self.visit_own_roots(visit);

        // Every OTHER live handler's stacks/ops. Without this, a GC in a
        // child executor rooted only the child's (empty) Activity stack and
        // swept the UI's Activities whenever the main task was between
        // executes (see HANDLER_ROOTS docs).
        for &hp in handler_registry().iter() {
            if core::ptr::eq(hp, self) {
                continue;
            }
            // SAFETY: scheduling contract per HANDLER_ROOTS — the owning
            // executor is parked while this collector runs.
            let h = unsafe { &*hp };
            h.visit_own_roots(visit);
        }

        // Everything else — native listener maps holding Views the Java heap
        // does not reference, plus the modules that own their own object refs
        // — reports itself through the registry rather than being enumerated
        // here. See `crate::gc_root_registration` for the list and
        // `crate::gc_roots` for why (audit P2-17).
        crate::gc_roots::visit_all(&mut *visit);
    }

    fn report_gc(&mut self, time_ns: u64, freed: usize, pre_gc_used: usize) {
        self.gc_time_ns += time_ns;
        self.gc_count += 1;
        self.gc_freed += freed as u32;
        self.total_gc_time_ns += time_ns;
        self.total_gc_count += 1;
        self.total_gc_freed += freed as u32;
        // GC fires at heap pressure peaks — sample the high-water mark.
        let pre_gc_used = pre_gc_used.min(u32::MAX as usize) as u32;
        if pre_gc_used > self.peak_used {
            self.peak_used = pre_gc_used;
        }
    }

    fn dispatch(
        &mut self,
        class_name: &str,
        method_name: &str,
        ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        // A site seen before goes straight to the module that claimed it, or
        // straight back to the builtins when none did (`dispatch_memo.rs`).
        // A call with no site (driven outside the interpreter, or a hashed
        // upcall) takes the full walk every time.
        let memo_key = ctx.dispatch_site();
        let remembered = memo_key.and_then(|(key, depth)| self.memo.get(key, depth));
        if remembered == Some(dispatch_memo::NONE) {
            return None;
        }
        // The names as the arms match them: two FNV-1a hashes, computed once
        // here (`ch::` / `mh::`); a memoised miss above pays for neither.
        let key = NativeKey::of(class_name, method_name);
        if let Some(module) = remembered {
            if let result @ Some(_) = self.dispatch_module(module, key, ctx) {
                return result;
            }
        }
        // The full walk, in the order the chain always had; the remembered
        // module, if any, has just declined and is not asked twice.
        for module in 0..Self::MODULES {
            if remembered == Some(module) {
                continue;
            }
            if let result @ Some(_) = self.dispatch_module(module, key, ctx) {
                if let Some((site, depth)) = memo_key {
                    self.memo.set(site, depth, module);
                }
                return result;
            }
        }
        if let Some((site, depth)) = memo_key {
            self.memo.set(site, depth, dispatch_memo::NONE);
        }
        // True native miss: no sub-dispatcher or arm above claimed this
        // (class, method). The JVM turns our None into NoSuchMethod; if
        // it's a known Android idiom picodroid omits, log the picodroid
        // alternative first (devs live in the sim, so println there).
        if let Some(hint) = class_registry::api_hint(class_name, method_name) {
            #[cfg(not(feature = "sim"))]
            defmt::warn!(
                "no native {=str}.{=str} — {=str}",
                class_name,
                method_name,
                hint
            );
            #[cfg(feature = "sim")]
            eprintln!("[sim] no native {class_name}.{method_name} — {hint}");
        } else if class_registry::is_excluded_on_this_board(class_name) {
            // The class exists in the SDK but this board dropped it to
            // fit flash, so the miss is a build-configuration answer,
            // not a missing implementation.
            #[cfg(not(feature = "sim"))]
            defmt::warn!(
                "{=str} is not built into this board's framework (framework_class_excludes)",
                class_name
            );
            #[cfg(feature = "sim")]
            eprintln!(
                "[sim] {class_name} is not built into this board's framework \
                 (framework_class_excludes in board.toml)"
            );
        }
        None
    }
    /// Polled at JVM safepoints so `pdb install` can stop a running app
    /// cooperatively.
    ///
    /// This was three cfg arms — the debug bridge on device, `false` on a
    /// device without it, and no override at all in the simulator. The
    /// platform hook already draws exactly that distinction, so asking it is
    /// both shorter and the only version that stays correct for a family
    /// whose bridge works differently.
    fn interrupted(&self) -> bool {
        crate::host::stop_requested()
    }

    // No simulator arm: the simulator runs the real FreeRTOS kernel with real
    // `Thread.start` children (docs/designs/freertos-host-sim.md, M7), so
    // `synchronized` must contend real kernel mutexes there too. These were
    // `cfg(not(feature = "sim"))` from before M7, which left the simulator's
    // monitors silent no-ops for a month after its threads became real.
    fn monitor_enter(&mut self, key: MonitorKey) -> Result<(), JvmError> {
        crate::monitor_store::enter(key)
    }

    fn monitor_exit(&mut self, key: MonitorKey) -> Result<(), JvmError> {
        crate::monitor_store::exit(key)
    }

    fn monitors_clear(&mut self) {
        crate::monitor_store::clear();
        #[cfg(has_json)]
        crate::json::pool::with_pool(|p| p.clear());
    }

    fn monitors_prune(&mut self, live: &dyn Fn(MonitorKey) -> bool) {
        crate::monitor_store::prune_dead(live);
    }

    /// Native state keyed by heap slots: the widget handle table binds each
    /// widget to the Java object its events go to (`handle_table::bind`),
    /// and the JSON node pool binds each `JSONObject`/`JSONArray` wrapper to
    /// its node. Drop the bindings the sweep freed, and reclaim the nodes no
    /// wrapper reaches any more (json::pool module docs).
    fn native_state_prune(&mut self, live: &dyn Fn(MonitorKey) -> bool) {
        crate::graphics::lvgl::handle_table::prune_dead_java(&|slot| {
            live(MonitorKey::Object(slot))
        });
        #[cfg(has_json)]
        crate::json::pool::with_pool(|p| p.prune(&|slot| live(MonitorKey::Object(slot))));
    }
}
