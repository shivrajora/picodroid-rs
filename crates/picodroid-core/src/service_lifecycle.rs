// SPDX-License-Identifier: GPL-3.0-only
//! Service lifecycle and registry.
//!
//! Owns the runtime state for `picodroid.app.Service` instances:
//!   * a small fixed registry (one entry per started/bound class),
//!   * a separate table of [`ConnectionEntry`]s keyed by Java
//!     `ServiceConnection` reference, scoped to the Activity that bound
//!     them so they auto-unbind when the owner pops,
//!   * the Android-canonical onCreate / onStartCommand / onBind /
//!     onUnbind / onDestroy callback sequencing.
//!
//! Services run on the main thread between frames; long-running work belongs
//! on a `java.lang.Thread`. There is no system-killing on an
//! MCU — `START_STICKY` is therefore vacuously true and `onStartCommand`'s
//! return value is ignored.
//!
//! `onServiceConnected` is delivered one main-loop turn after the bind that
//! obtained the binder, as a [`PendingServiceOp::Connected`] queued at the
//! head of the pending ops: the callback is where an app does its
//! connect-time refresh, and on the RP2350 that paint shared one slow span
//! with the Service's own onCreate and onBind (claudeusage D4). Ordering is
//! kept — onBind before onServiceConnected, and whatever the app queued after
//! its bind (an unbind, an Activity launch) waits behind the connect — so an
//! app that binds and unbinds in one callback sees what it always saw.

#![cfg(not(test))]

use core::cell::Cell;

use pico_jvm::types::{JvmError, Value};
use pico_jvm::{Jvm, SharedJvmHeap};

use crate::dispatch_sites::{self, DISPATCH_SITES};
use crate::native_handler::{PendingOp, PendingServiceOp, PicodroidNativeHandler};
use crate::util::local::Core0;

const MAX_SERVICES: usize = 8;
const MAX_CONNECTIONS: usize = 16;

/// One running Service. Cleared from the registry when neither
/// `started` nor `bind_count > 0`.
#[derive(Copy, Clone)]
struct ServiceEntry {
    obj_ref: u16,
    class_name: &'static str,
    /// Cached IBinder returned by the most recent `onBind`. Reused for
    /// subsequent binds — Android's contract is "one onBind per service
    /// instance" until the last unbind.
    binder_ref: Option<u16>,
    started: bool,
    bind_count: u16,
    foreground_id: Option<i32>,
    next_start_id: i32,
    /// Set when `onUnbind` returned `true` and the bind count hit 0 — the
    /// next bind invokes `onRebind` (reusing the cached binder) instead of
    /// `onBind`. Cleared on rebind or destroy.
    rebind_pending: bool,
}

/// One live `ServiceConnection`. Owner is the Activity that called
/// `bindService`; 0 means application-scoped (no Activity on the stack).
#[derive(Copy, Clone)]
struct ConnectionEntry {
    conn_ref: u16,
    service_class: &'static str,
    owner_activity_ref: u16,
}

struct Tables {
    /// Registry — fixed-size to avoid heap growth on the hot path. Walking 8
    /// entries on lookup is cheaper than a hash map for the expected service
    /// counts on an MCU.
    services: [Cell<Option<ServiceEntry>>; MAX_SERVICES],
    /// Connection table — fixed-size for the same reason.
    connections: [Cell<Option<ConnectionEntry>>; MAX_CONNECTIONS],
}

// Every entry point runs on a JVM task — the op processors between frames,
// the foreground calls from natives, the GC root walk from the collecting
// task — and no interrupt handler or core-1 task reaches the tables.
// SAFETY: so all access is from core-0 JVM tasks, one at a time.
static TABLES: Core0<Tables> = unsafe {
    Core0::new(Tables {
        services: [const { Cell::new(None) }; MAX_SERVICES],
        connections: [const { Cell::new(None) }; MAX_CONNECTIONS],
    })
};

fn registry() -> &'static [Cell<Option<ServiceEntry>>] {
    &TABLES.services
}

fn connections() -> &'static [Cell<Option<ConnectionEntry>>] {
    &TABLES.connections
}

/// The Service in `slot`, by value.
fn service(slot: usize) -> Option<ServiceEntry> {
    registry()[slot].get()
}

/// Run `f` on the Service in `slot`: copied out, changed, copied back, so a
/// Java callback can never find the table borrowed. `None` (and `f` not run)
/// when the slot is empty.
fn update_service<R>(slot: usize, f: impl FnOnce(&mut ServiceEntry) -> R) -> Option<R> {
    let cell = &registry()[slot];
    let mut e = cell.get()?;
    let r = f(&mut e);
    cell.set(Some(e));
    Some(r)
}

/// Emit GC roots for every object ref stored in service-lifecycle native state.
///
/// Live Service instances and ServiceConnection objects are held only by
/// the registry/connections tables; without rooting them, GC sweeps them
/// the moment they fall off the Java frame stack.
pub fn visit_gc_roots(visit: &mut dyn FnMut(pico_jvm::types::Value)) {
    use pico_jvm::types::Value;
    for e in registry().iter().filter_map(Cell::get) {
        visit(Value::ObjectRef(e.obj_ref));
        if let Some(b) = e.binder_ref {
            visit(Value::ObjectRef(b));
        }
    }
    for c in connections().iter().filter_map(Cell::get) {
        visit(Value::ObjectRef(c.conn_ref));
        if c.owner_activity_ref != 0 {
            visit(Value::ObjectRef(c.owner_activity_ref));
        }
    }
}

fn registry_find(class_name: &str) -> Option<usize> {
    registry()
        .iter()
        .position(|e| matches!(e.get(), Some(s) if s.class_name == class_name))
}

/// Whether an instance of the Service `class_name` exists.
pub(crate) fn is_running(class_name: &str) -> bool {
    registry_find(class_name).is_some()
}

fn connection_find(conn_ref: u16) -> Option<usize> {
    connections()
        .iter()
        .position(|c| matches!(c.get(), Some(e) if e.conn_ref == conn_ref))
}

fn dispatch_class(idx: usize) -> &'static str {
    DISPATCH_SITES[idx].0
}

fn dispatch_method(idx: usize) -> &'static str {
    DISPATCH_SITES[idx].1
}

/// Process one [`PendingServiceOp`]. Caller is `lifecycle::process_pending_op`,
/// which is called between frames so the JVM is quiescent.
pub(crate) fn process_pending_service_op(
    jvm: &mut Jvm,
    op: PendingServiceOp,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    match op {
        PendingServiceOp::Start {
            class_name,
            intent_ref,
        } => process_start(jvm, class_name, intent_ref, heap, handler),
        PendingServiceOp::Stop { class_name } => process_stop(jvm, class_name, heap, handler),
        PendingServiceOp::Bind {
            class_name,
            intent_ref,
            conn_ref,
            owner_activity_ref,
        } => process_bind(
            jvm,
            class_name,
            intent_ref,
            conn_ref,
            owner_activity_ref,
            heap,
            handler,
        ),
        PendingServiceOp::Unbind { conn_ref } => process_unbind(jvm, conn_ref, heap, handler),
        PendingServiceOp::Connected {
            conn_ref,
            binder_ref,
            owner_activity_ref,
            ..
        } => process_connected(jvm, conn_ref, binder_ref, owner_activity_ref, heap, handler),
    }
}

/// Synchronously promote a Service to foreground — invoked from the native
/// dispatcher when the Service calls `startForeground`. Title/text are
/// already resolved by the caller (no JVM access needed here). Returns
/// `false` if the service isn't in the registry, in which case the
/// notification is dropped.
pub(crate) fn set_foreground(class_name: &str, notif_id: i32, title: &str, text: &str) -> bool {
    let slot = match registry_find(class_name) {
        Some(i) => i,
        None => return false,
    };
    update_service(slot, |e| e.foreground_id = Some(notif_id)).unwrap();
    crate::notification::notify(notif_id, title, text);
    true
}

/// Synchronously demote — invoked from the native dispatcher.
pub(crate) fn clear_foreground(class_name: &str, remove: bool) {
    if let Some(slot) = registry_find(class_name) {
        let id = update_service(slot, |e| e.foreground_id.take()).unwrap();
        if remove {
            if let Some(id) = id {
                crate::notification::cancel(id);
            }
        }
    }
}

/// Last-bind cleanup when an Activity is popped. Walks the connections,
/// unbinds each conn owned by `activity_ref` (silently, as Android unbinds
/// a leaked connection), decrements bind counts, and runs `onDestroy` for
/// any service that falls to (started=false, bind_count=0).
pub(crate) fn unbind_owned_by(
    activity_ref: u16,
    jvm: &mut Jvm,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) {
    // Snapshot indices first — process_unbind mutates the connections.
    let mut victims: [u16; MAX_CONNECTIONS] = [0; MAX_CONNECTIONS];
    let mut n = 0;
    for e in connections().iter().filter_map(Cell::get) {
        if e.owner_activity_ref == activity_ref {
            victims[n] = e.conn_ref;
            n += 1;
        }
    }
    for &conn_ref in &victims[..n] {
        let _ = process_unbind(jvm, conn_ref, heap, handler);
    }
}

/// App-exit teardown: run `onDestroy` on every still-live Service. Called
/// from the activity-stack teardown path in `lifecycle.rs`.
pub(crate) fn destroy_all(
    jvm: &mut Jvm,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) {
    // Snapshot to avoid iterator-vs-mutation issues (each onDestroy may
    // observe other entries via static state).
    let mut victims: [Option<(u16, &'static str, Option<i32>)>; MAX_SERVICES] =
        [None; MAX_SERVICES];
    for (i, e) in registry().iter().enumerate() {
        if let Some(s) = e.get() {
            victims[i] = Some((s.obj_ref, s.class_name, s.foreground_id));
        }
    }
    for v in victims.iter().flatten() {
        // Clear the banner first, as maybe_destroy does — the app-exit path
        // used to leave a foreground Service's notification on screen.
        if let Some(id) = v.2 {
            crate::notification::cancel(id);
        }
        let _ = invoke_trampoline(jvm, dispatch_sites::SERVICE_ON_DESTROY, v.0, heap, handler);
    }
    // Wipe the registry — apps that re-enter run_application get a fresh slate.
    for e in registry() {
        e.set(None);
    }
    for c in connections() {
        c.set(None);
    }
}

// ── Op processors ────────────────────────────────────────────────────────

fn ensure_registered(
    class_name: &'static str,
    jvm: &mut Jvm,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> Option<usize> {
    if let Some(i) = registry_find(class_name) {
        return Some(i);
    }
    let obj_ref = crate::lifecycle::instantiate_component(jvm, class_name, heap, handler)?;
    let slot = registry().iter().position(|e| e.get().is_none())?;
    registry()[slot].set(Some(ServiceEntry {
        obj_ref,
        class_name,
        binder_ref: None,
        started: false,
        bind_count: 0,
        foreground_id: None,
        next_start_id: 0,
        rebind_pending: false,
    }));
    if invoke_lifecycle(
        jvm,
        class_name,
        dispatch_sites::SERVICE_ON_CREATE,
        obj_ref,
        heap,
        handler,
    )
    .is_break()
    {
        return None;
    }
    Some(slot)
}

fn process_start(
    jvm: &mut Jvm,
    class_name: &'static str,
    intent_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let slot = match ensure_registered(class_name, jvm, heap, handler) {
        Some(s) => s,
        None => return crate::lifecycle::LifecycleControl::Continue,
    };
    let (obj_ref, start_id) = update_service(slot, |entry| {
        entry.started = true;
        entry.next_start_id += 1;
        (entry.obj_ref, entry.next_start_id)
    })
    .unwrap();
    invoke_service_on_start_command(
        jvm, class_name, obj_ref, intent_ref, start_id, heap, handler,
    )
}

/// Whether `start_id` is the most recent `onStartCommand` id issued to the
/// Service of `class_name` — the `stopSelfResult` guard. False if the Service
/// isn't started, was never registered, or a newer start has since arrived.
pub(crate) fn is_latest_start_id(class_name: &str, start_id: i32) -> bool {
    match registry_find(class_name) {
        Some(slot) => service(slot)
            .map(|e| e.started && start_id >= 1 && e.next_start_id == start_id)
            .unwrap_or(false),
        None => false,
    }
}

fn process_stop(
    jvm: &mut Jvm,
    class_name: &'static str,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let slot = match registry_find(class_name) {
        Some(i) => i,
        None => return crate::lifecycle::LifecycleControl::Continue,
    };
    update_service(slot, |entry| entry.started = false).unwrap();
    maybe_destroy(jvm, slot, heap, handler)
}

fn process_bind(
    jvm: &mut Jvm,
    class_name: &'static str,
    intent_ref: u16,
    conn_ref: u16,
    owner_activity_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    // Refuse up front when the connection table is full: recording nothing
    // while still bumping bind_count and delivering onServiceConnected left a
    // bind that unbindService could never find, so the Service never reached
    // onDestroy. Every other cap in this file is loud; this one was silent.
    if connections().iter().all(|c| c.get().is_some()) {
        crate::pd_warn!(
            "bindService: connection table full ({} connections), bind dropped",
            MAX_CONNECTIONS
        );
        return crate::lifecycle::LifecycleControl::Continue;
    }
    let slot = match ensure_registered(class_name, jvm, heap, handler) {
        Some(s) => s,
        None => return crate::lifecycle::LifecycleControl::Continue,
    };
    // First bind triggers onBind; subsequent ones reuse the cached IBinder.
    // A bind while rebind_pending (onUnbind returned true earlier) invokes
    // onRebind instead and reuses the cached binder — Android's contract.
    let (obj_ref, first_bind, rebinding) = update_service(slot, |entry| {
        let first = entry.bind_count == 0;
        let rebinding = first && entry.rebind_pending;
        entry.bind_count = entry.bind_count.saturating_add(1);
        entry.rebind_pending = false;
        (entry.obj_ref, first, rebinding)
    })
    .unwrap();
    if rebinding {
        // Reuse the cached binder; deliver onRebind(intent), not onBind.
        // onRebind is void — invoke via the bool helper and ignore the result.
        let _ = invoke_service_returning_bool(
            jvm,
            class_name,
            obj_ref,
            intent_ref,
            dispatch_sites::SERVICE_ON_REBIND,
            heap,
            handler,
        );
    } else if first_bind {
        match invoke_service_returning_object(
            jvm,
            class_name,
            obj_ref,
            intent_ref,
            dispatch_sites::SERVICE_ON_BIND,
            heap,
            handler,
        ) {
            Ok(binder) => {
                update_service(slot, |e| e.binder_ref = binder).unwrap();
            }
            Err(crate::lifecycle::LifecycleControl::Break) => {
                return crate::lifecycle::LifecycleControl::Break
            }
            Err(_) => {}
        }
    }
    // Record the connection.
    if let Some(slot) = connections().iter().position(|c| c.get().is_none()) {
        connections()[slot].set(Some(ConnectionEntry {
            conn_ref,
            service_class: class_name,
            owner_activity_ref,
        }));
    }
    // Queue onServiceConnected for the next turn of the main loop, with the
    // cached IBinder, ahead of everything the app queued after the bind.
    // Held through the rest of this drain (see `PendingServiceOp::Connected`);
    // the wake brings the loop straight back for it, so the callback follows
    // within a tick, in its own span.
    let Some(binder_ref) = service(slot).unwrap().binder_ref else {
        return crate::lifecycle::LifecycleControl::Continue;
    };
    let queued = handler.enqueue_op_front(PendingOp::Service(PendingServiceOp::Connected {
        conn_ref,
        binder_ref,
        owner_activity_ref,
        held: true,
    }));
    if queued {
        crate::executors::main_queue::enqueue_wake();
        return crate::lifecycle::LifecycleControl::Continue;
    }
    // The queue is full (it has already warned): deliver now rather than
    // never.
    process_connected(jvm, conn_ref, binder_ref, owner_activity_ref, heap, handler)
}

/// Deliver a queued `onServiceConnected`, unless the connection or its
/// owner went away in the meantime.
fn process_connected(
    jvm: &mut Jvm,
    conn_ref: u16,
    binder_ref: u16,
    owner_activity_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    // Unbound before delivery (the app left before the turn came): a
    // connection the app no longer holds gets no callback.
    let Some(service_class) = connection_find(conn_ref)
        .and_then(|i| connections()[i].get())
        .map(|c| c.service_class)
    else {
        return crate::lifecycle::LifecycleControl::Continue;
    };
    // Only if the owner Activity is still the current (top) one. picodroid
    // frees a covered Activity's content view (handle_pop_op / the push path
    // park it), so a bind whose owner was since covered or replaced — e.g. a
    // rapid double-launch that stacks two of the same Activity before either
    // bind is processed — must NOT run its callback: `onServiceConnected`
    // typically mutates the owner's view tree (HistoryActivity adds rows to
    // its list), and that tree is gone, so `lv_obj_set_parent` would
    // dereference a freed object (use-after-free → segfault). `owner == 0`
    // means a non-Activity binder (Application/Service context), which has
    // no view tree to go stale.
    let owner_is_live = owner_activity_ref == 0
        || handler
            .current_activity()
            .is_some_and(|(top_ref, _)| top_ref == owner_activity_ref);
    if !owner_is_live {
        return crate::lifecycle::LifecycleControl::Continue;
    }
    invoke_connection_connected(jvm, conn_ref, service_class, binder_ref, heap, handler)
}

fn process_unbind(
    jvm: &mut Jvm,
    conn_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let conn_slot = match connection_find(conn_ref) {
        Some(i) => i,
        None => return crate::lifecycle::LifecycleControl::Continue,
    };
    let class_name = connections()[conn_slot].get().unwrap().service_class;
    connections()[conn_slot].set(None);
    // No `onServiceDisconnected`: Android delivers it only when a service's
    // process dies, never for the app's own `unbindService` or for a
    // connection its Activity leaked. Delivering it here turned the usual
    // "rebind in onServiceDisconnected" pattern into a bind by a dying
    // Activity, so the service never reached `onDestroy`.

    let svc_slot = match registry_find(class_name) {
        Some(i) => i,
        None => return crate::lifecycle::LifecycleControl::Continue,
    };
    let last_unbind = update_service(svc_slot, |entry| {
        entry.bind_count = entry.bind_count.saturating_sub(1);
        entry.bind_count == 0
    })
    .unwrap();
    if last_unbind {
        let (obj_ref, class_name) = {
            let e = service(svc_slot).unwrap();
            (e.obj_ref, e.class_name)
        };
        // We don't carry an Intent for unbind — pass null. onUnbind returning
        // true requests onRebind on the next bind (Android contract).
        let rebind = invoke_service_returning_bool(
            jvm,
            class_name,
            obj_ref,
            0,
            dispatch_sites::SERVICE_ON_UNBIND,
            heap,
            handler,
        );
        update_service(svc_slot, |e| e.rebind_pending = rebind);
    }
    maybe_destroy(jvm, svc_slot, heap, handler)
}

fn maybe_destroy(
    jvm: &mut Jvm,
    slot: usize,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let (obj_ref, class_name, do_destroy) = {
        let e = service(slot).unwrap();
        (e.obj_ref, e.class_name, !e.started && e.bind_count == 0)
    };
    if !do_destroy {
        return crate::lifecycle::LifecycleControl::Continue;
    }
    // Cancel any outstanding foreground notification before tearing down.
    let foreground_id = service(slot).unwrap().foreground_id;
    if let Some(id) = foreground_id {
        crate::notification::cancel(id);
    }
    registry()[slot].set(None);
    crate::pd_info!("service: destroy {}", class_name);
    invoke_trampoline(
        jvm,
        dispatch_sites::SERVICE_ON_DESTROY,
        obj_ref,
        heap,
        handler,
    )
}

/// A `final perform*` trampoline the framework base class declares: entered
/// on the class the site names (its own `invokevirtual` walks the
/// hierarchy), never by name on the runtime subclass.
fn invoke_trampoline(
    jvm: &mut Jvm,
    site_idx: usize,
    obj_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    match jvm.invoke_instance(
        dispatch_class(site_idx),
        dispatch_method(site_idx),
        obj_ref,
        heap,
        handler,
    ) {
        Ok(()) => crate::lifecycle::LifecycleControl::Continue,
        Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
        // As the by-name path before it: a failed destroy is not fatal.
        Err(_) => crate::lifecycle::LifecycleControl::Continue,
    }
}

// ── Bytecode invocation helpers ─────────────────────────────────────────

fn invoke_lifecycle(
    jvm: &mut Jvm,
    runtime_class: &'static str,
    site_idx: usize,
    obj_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let method = dispatch_method(site_idx);
    // Try the runtime subclass first; fall back to the framework default
    // (no-op) if the subclass doesn't override.
    match jvm.invoke_instance(runtime_class, method, obj_ref, heap, handler) {
        Ok(()) => crate::lifecycle::LifecycleControl::Continue,
        Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
        Err(JvmError::MethodNotFound) => {
            let fallback = dispatch_class(site_idx);
            match jvm.invoke_instance(fallback, method, obj_ref, heap, handler) {
                Ok(()) => crate::lifecycle::LifecycleControl::Continue,
                Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
                Err(_) => crate::lifecycle::LifecycleControl::Continue,
            }
        }
        Err(_) => crate::lifecycle::LifecycleControl::Continue,
    }
}

fn invoke_service_on_start_command(
    jvm: &mut Jvm,
    runtime_class: &'static str,
    obj_ref: u16,
    intent_ref: u16,
    start_id: i32,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let method = dispatch_method(dispatch_sites::SERVICE_ON_START_COMMAND);
    // Android's `onStartCommand(Intent, int flags, int startId)`. `flags` is
    // always 0: START_FLAG_REDELIVERY / START_FLAG_RETRY describe redelivery
    // after a process kill, and a Service is never killed here.
    let extra = [
        intent_ref_value(intent_ref),
        Value::Int(0),
        Value::Int(start_id),
    ];
    match jvm.invoke_instance_with_args_returning(
        runtime_class,
        method,
        obj_ref,
        &extra,
        heap,
        handler,
    ) {
        Ok(_) => crate::lifecycle::LifecycleControl::Continue,
        Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
        Err(JvmError::MethodNotFound) => {
            let fallback = dispatch_class(dispatch_sites::SERVICE_ON_START_COMMAND);
            match jvm.invoke_instance_with_args_returning(
                fallback, method, obj_ref, &extra, heap, handler,
            ) {
                Ok(_) => crate::lifecycle::LifecycleControl::Continue,
                Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
                Err(_) => crate::lifecycle::LifecycleControl::Continue,
            }
        }
        Err(_) => crate::lifecycle::LifecycleControl::Continue,
    }
}

fn invoke_service_returning_object(
    jvm: &mut Jvm,
    runtime_class: &'static str,
    obj_ref: u16,
    intent_ref: u16,
    site_idx: usize,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> Result<Option<u16>, crate::lifecycle::LifecycleControl> {
    let method = dispatch_method(site_idx);
    let extra = [intent_ref_value(intent_ref)];
    let result = jvm.invoke_instance_with_args_returning(
        runtime_class,
        method,
        obj_ref,
        &extra,
        heap,
        handler,
    );
    match result {
        Ok(Some(Value::ObjectRef(r))) => Ok(Some(r)),
        Ok(_) => Ok(None),
        Err(JvmError::Interrupted) => Err(crate::lifecycle::LifecycleControl::Break),
        Err(JvmError::MethodNotFound) => {
            let fallback = dispatch_class(site_idx);
            match jvm.invoke_instance_with_args_returning(
                fallback, method, obj_ref, &extra, heap, handler,
            ) {
                Ok(Some(Value::ObjectRef(r))) => Ok(Some(r)),
                Ok(_) => Ok(None),
                Err(JvmError::Interrupted) => Err(crate::lifecycle::LifecycleControl::Break),
                Err(_) => Ok(None),
            }
        }
        Err(_) => Ok(None),
    }
}

fn invoke_service_returning_bool(
    jvm: &mut Jvm,
    runtime_class: &'static str,
    obj_ref: u16,
    intent_ref: u16,
    site_idx: usize,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> bool {
    let method = dispatch_method(site_idx);
    let extra = [intent_ref_value(intent_ref)];
    let r = jvm.invoke_instance_with_args_returning(
        runtime_class,
        method,
        obj_ref,
        &extra,
        heap,
        handler,
    );
    match r {
        Ok(Some(Value::Int(n))) => n != 0,
        Err(JvmError::MethodNotFound) => {
            let fallback = dispatch_class(site_idx);
            matches!(
                jvm.invoke_instance_with_args_returning(
                    fallback, method, obj_ref, &extra, heap, handler
                ),
                Ok(Some(Value::Int(n))) if n != 0
            )
        }
        _ => false,
    }
}

/// The live Service of `class_name` as a callback argument, or `null` when it
/// is already gone.
fn service_value(class_name: &str) -> Value {
    match registry_find(class_name).and_then(service) {
        Some(e) => Value::ObjectRef(e.obj_ref),
        None => Value::Null,
    }
}

/// Run a `Context.dispatchService*` bridge: it calls the connection from
/// bytecode, with the Service's `ComponentName`.
fn invoke_connection_bridge(
    jvm: &mut Jvm,
    site_idx: usize,
    args: &[Value],
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    match jvm.invoke_static_with_args(
        dispatch_class(site_idx),
        dispatch_method(site_idx),
        args,
        heap,
        handler,
    ) {
        Ok(()) => crate::lifecycle::LifecycleControl::Continue,
        Err(JvmError::Interrupted) => crate::lifecycle::LifecycleControl::Break,
        Err(_) => crate::lifecycle::LifecycleControl::Continue,
    }
}

fn invoke_connection_connected(
    jvm: &mut Jvm,
    conn_ref: u16,
    service_class: &str,
    binder_ref: u16,
    heap: &mut SharedJvmHeap,
    handler: &mut PicodroidNativeHandler,
) -> crate::lifecycle::LifecycleControl {
    let args = [
        Value::ObjectRef(conn_ref),
        service_value(service_class),
        Value::ObjectRef(binder_ref),
    ];
    invoke_connection_bridge(jvm, dispatch_sites::SERVICE_CONNECTED, &args, heap, handler)
}

fn intent_ref_value(intent_ref: u16) -> Value {
    if intent_ref == 0 {
        Value::Null
    } else {
        Value::ObjectRef(intent_ref)
    }
}
