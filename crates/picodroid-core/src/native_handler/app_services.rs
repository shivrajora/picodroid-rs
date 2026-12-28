// SPDX-License-Identifier: GPL-3.0-only
//! Native bridge for `Context.{start,stop,bind,unbind}Service`,
//! `Service.{stopSelf,startForeground,stopForeground}`, and
//! `NotificationManager.{notify,cancel}`.
//!
//! Each entry just packages the call site's arguments into a
//! [`PendingServiceOp`] and queues it on the handler. The actual lifecycle
//! callbacks (onCreate, onStartCommand, onBind, ...) run between frames in
//! [`crate::service_lifecycle`].
use crate::shrink_names::{ch, mh};
use pico_jvm::NativeKey;

use pico_jvm::native::NativeContext;
use pico_jvm::types::{JvmError, Value};

use super::PendingServiceOp;
use super::{PendingOp, PicodroidNativeHandler};

/// Try to handle a `(class, method)` call. Returns `Some(...)` only when
/// this dispatcher recognises the method.
pub(super) fn dispatch(
    handler: &mut PicodroidNativeHandler,
    key: NativeKey,
    ctx: &mut NativeContext<'_>,
) -> Option<Result<Option<Value>, JvmError>> {
    // Context.startService / stopService / nativeBindService / unbindService —
    // matched on method name regardless of receiver class because the JVM
    // dispatches with the runtime subclass (Activity/Application/...).
    match key.method {
        mh::nativeStartService => return Some(handle_start_service(handler, ctx)),
        mh::nativeStopService => return Some(handle_stop_service(handler, ctx)),
        mh::nativeBindService => return Some(handle_bind_service(handler, ctx)),
        mh::unbindService => return Some(handle_unbind_service(handler, ctx)),
        _ => {}
    }
    // NotificationManager.{notify,cancel} — gated on the class because
    // `notify` collides with `Object.notify()`, which the JVM's builtin
    // handler owns.
    if key.class == ch::picodroid_app_NotificationManager {
        return match key.method {
            mh::notify => Some(handle_notification_notify(ctx)),
            mh::cancel => Some(handle_notification_cancel(ctx)),
            _ => None,
        };
    }
    // Service-specific methods — these arrive with the runtime Service
    // subclass as `class_name`, so we don't gate on it.
    match key.method {
        mh::stopSelf => Some(handle_stop_self(handler, ctx)),
        mh::stopSelfResult => Some(handle_stop_self_result(handler, ctx)),
        mh::startForeground => Some(handle_start_foreground(handler, ctx)),
        mh::stopForeground => Some(handle_stop_foreground(handler, ctx)),
        _ => None,
    }
}

/// `NotificationManager.notify(int, Notification)` — post or replace the
/// banner. Shares the tracker `Service.startForeground` posts through, so an
/// app-posted notification and a foreground-service one can't both claim the
/// slot; last writer wins, matching Android's id-keyed replace.
fn handle_notification_notify(ctx: &NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let Some(Value::Int(notif_id)) = ctx.args.get(1) else {
        return Ok(None);
    };
    let Some(Value::ObjectRef(notif_ref)) = ctx.args.get(2) else {
        return Ok(None);
    };
    let title = read_string_field(ctx, *notif_ref, 0).unwrap_or("");
    let text = read_string_field(ctx, *notif_ref, 1).unwrap_or("");
    crate::notification::notify(*notif_id, title, text);
    Ok(None)
}

/// `NotificationManager.cancel(int)` — clear the banner if it currently
/// shows this id (a no-op otherwise, as on Android).
fn handle_notification_cancel(ctx: &NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let Some(Value::Int(notif_id)) = ctx.args.get(1) else {
        return Ok(None);
    };
    crate::notification::cancel(*notif_id);
    Ok(None)
}

fn intent_target_class(ctx: &NativeContext<'_>, intent_ref: u16) -> Option<&'static str> {
    let name_idx = match ctx.objects.get_field(intent_ref, 0) {
        Some(Value::Reference(idx)) => idx,
        _ => return None,
    };
    let s = ctx.strings.resolve(name_idx)?;
    // The Intent's targetClassName is `Class.getName().replace('.', '/')` — a
    // runtime dynamic String whose backing buffer the GC can free. It must NOT
    // be transmuted to `&'static` and stored in the service registry / an
    // enqueued op. Canonicalize to the loaded class file's Flash-backed name,
    // which lives for the JVM's lifetime. Returns None for a class that isn't
    // loaded (which could not be instantiated as a Service anyway).
    ctx.canonical_class_name(s)
}

fn obj_class_name(ctx: &NativeContext<'_>, obj_ref: u16) -> Option<&'static str> {
    // `class_name` returns the object's `class_table` entry, which is a
    // genuinely-`'static` Flash-backed name (see `ObjectHeap::alloc_with_defaults`).
    ctx.objects.class_name(obj_ref)
}

fn handle_start_service(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    if let Some(Value::ObjectRef(intent_ref)) = ctx.args.get(1) {
        if let Some(class_name) = intent_target_class(ctx, *intent_ref) {
            let queued = handler.enqueue_op(PendingOp::Service(PendingServiceOp::Start {
                class_name,
                intent_ref: *intent_ref,
            }));
            if !queued {
                return Err(super::queue_full(ctx));
            }
        }
    }
    Ok(None)
}

/// `Context.nativeStopService(Intent)`: whether the Service was running, or
/// about to be (`startService` earlier in the same callback).
fn handle_stop_service(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    let mut running = false;
    if let Some(Value::ObjectRef(intent_ref)) = ctx.args.get(1) {
        if let Some(class_name) = intent_target_class(ctx, *intent_ref) {
            running = handler.has_pending_service_start(class_name)
                || crate::service_lifecycle::is_running(class_name);
            if !handler.enqueue_op(PendingOp::Service(PendingServiceOp::Stop { class_name })) {
                return Err(super::queue_full(ctx));
            }
        }
    }
    Ok(Some(Value::Int(running as i32)))
}

/// `Context.nativeBindService(Intent, ServiceConnection)`, the native half of
/// `bindService`. Answers Android's boolean: whether the Service was found
/// and the bind queued.
fn handle_bind_service(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    const NOT_FOUND: Result<Option<Value>, JvmError> = Ok(Some(Value::Int(0)));
    let Some(Value::ObjectRef(intent_ref)) = ctx.args.get(1) else {
        return NOT_FOUND;
    };
    let Some(Value::ObjectRef(conn_ref)) = ctx.args.get(2) else {
        return NOT_FOUND;
    };
    let Some(class_name) = intent_target_class(ctx, *intent_ref) else {
        return NOT_FOUND;
    };
    let owner = handler.current_activity().map(|(r, _)| r).unwrap_or(0);
    let queued = handler.enqueue_op(PendingOp::Service(PendingServiceOp::Bind {
        class_name,
        intent_ref: *intent_ref,
        conn_ref: *conn_ref,
        owner_activity_ref: owner,
    }));
    if !queued {
        return Err(super::queue_full(ctx));
    }
    Ok(Some(Value::Int(1)))
}

fn handle_unbind_service(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    if let Some(Value::ObjectRef(conn_ref)) = ctx.args.get(1) {
        let queued = handler.enqueue_op(PendingOp::Service(PendingServiceOp::Unbind {
            conn_ref: *conn_ref,
        }));
        if !queued {
            return Err(super::queue_full(ctx));
        }
    }
    Ok(None)
}

fn handle_stop_self(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    if let Some(Value::ObjectRef(this_ref)) = ctx.args.first() {
        if let Some(class_name) = obj_class_name(ctx, *this_ref) {
            if !handler.enqueue_op(PendingOp::Service(PendingServiceOp::Stop { class_name })) {
                return Err(super::queue_full(ctx));
            }
        }
    }
    Ok(None)
}

/// `Service.stopSelfResult(int startId)` — stop only if `startId` is the most
/// recent onStartCommand id. Returns the boolean Android promises.
fn handle_stop_self_result(
    handler: &mut PicodroidNativeHandler,
    ctx: &mut NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    let this_ref = match ctx.args.first() {
        Some(Value::ObjectRef(r)) => *r,
        _ => return Ok(Some(Value::Int(0))),
    };
    let start_id = match ctx.args.get(1) {
        Some(Value::Int(c)) => *c,
        _ => return Ok(Some(Value::Int(0))),
    };
    let Some(class_name) = obj_class_name(ctx, this_ref) else {
        return Ok(Some(Value::Int(0)));
    };
    let stop = crate::service_lifecycle::is_latest_start_id(class_name, start_id);
    if stop && !handler.enqueue_op(PendingOp::Service(PendingServiceOp::Stop { class_name })) {
        return Err(super::queue_full(ctx));
    }
    Ok(Some(Value::Int(stop as i32)))
}

/// `Service.startForeground(int id, Notification n)` is processed
/// synchronously: if it were queued like other ops, a `stopSelf` issued on
/// the same frame would destroy the Service before the foreground state
/// landed. The notification fields are read off the heap here — no JVM
/// re-entry needed.
fn handle_start_foreground(
    _handler: &mut PicodroidNativeHandler,
    ctx: &NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    let Some(Value::ObjectRef(this_ref)) = ctx.args.first() else {
        return Ok(None);
    };
    let Some(Value::Int(notif_id)) = ctx.args.get(1) else {
        return Ok(None);
    };
    let Some(Value::ObjectRef(notif_ref)) = ctx.args.get(2) else {
        return Ok(None);
    };
    let Some(class_name) = obj_class_name(ctx, *this_ref) else {
        return Ok(None);
    };
    let title = read_string_field(ctx, *notif_ref, 0).unwrap_or("");
    let text = read_string_field(ctx, *notif_ref, 1).unwrap_or("");
    crate::service_lifecycle::set_foreground(class_name, *notif_id, title, text);
    Ok(None)
}

fn handle_stop_foreground(
    _handler: &mut PicodroidNativeHandler,
    ctx: &NativeContext<'_>,
) -> Result<Option<Value>, JvmError> {
    let Some(Value::ObjectRef(this_ref)) = ctx.args.first() else {
        return Ok(None);
    };
    let Some(Value::Int(remove)) = ctx.args.get(1) else {
        return Ok(None);
    };
    let Some(class_name) = obj_class_name(ctx, *this_ref) else {
        return Ok(None);
    };
    crate::service_lifecycle::clear_foreground(class_name, *remove != 0);
    Ok(None)
}

fn read_string_field<'a>(ctx: &'a NativeContext<'_>, obj_ref: u16, slot: usize) -> Option<&'a str> {
    match ctx.objects.get_field(obj_ref, slot) {
        Some(Value::Reference(idx)) => ctx.strings.resolve(idx),
        _ => None,
    }
}
