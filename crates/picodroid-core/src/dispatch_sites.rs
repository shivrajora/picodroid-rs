// SPDX-License-Identifier: GPL-3.0-only
//! Widget-callback dispatch site registry.
//!
//! Every `dispatch_*` function in `lifecycle.rs` invokes a fixed Java `fire*`
//! method on a framework class (View.fireClick, ToggleButton.fireCheckedChanged,
//! …). Under `--shrink` the loaded class is renamed (e.g. `picodroid/widget/
//! ToggleButton` → `a/AP`), so every name here is spelled through
//! `shrink_names::c` — the loaded spelling in either build mode.
//!
//! This module exists so the set of (class, method) pairs is declared ONCE.
//! `lifecycle.rs` indexes into [`DISPATCH_SITES`] via the per-site constants
//! below. The test in this module then iterates the same table and asserts
//! every entry resolves to a real method in the loaded framework under the
//! active shrink map — exactly what the event loop needs at runtime.
//!
//! Adding a new widget callback = append one entry + add one index
//! constant; the test auto-covers it.

// Indices read by `lifecycle.rs::dispatch_*`; unused from test builds, where
// `mod lifecycle` is cfg'd out but the const table is still iterated.

use crate::shrink_names::c;
use crate::shrink_names::m;
pub const BUTTON: usize = 0;
pub const TOGGLE_BUTTON: usize = 1;
pub const SWITCH: usize = 2;
pub const CHECKBOX: usize = 3;
pub const SEEK_BAR: usize = 4;
pub const SPINNER: usize = 5;
pub const VIEW_KEY: usize = 6;
pub const EXECUTORS_DISPATCH: usize = 7;
pub const ALERT_DIALOG: usize = 8;
// Activity lifecycle callbacks. Every one is a `final` `perform*` trampoline
// on `picodroid/app/Activity` (see the note at ACTIVITY_SAVE_INSTANCE_STATE).
pub const ACTIVITY_ON_CREATE: usize = 9;
pub const ACTIVITY_ON_START: usize = 10;
pub const ACTIVITY_ON_RESUME: usize = 11;
pub const ACTIVITY_ON_PAUSE: usize = 12;
pub const ACTIVITY_ON_STOP: usize = 13;
pub const ACTIVITY_ON_DESTROY: usize = 14;
pub const ACTIVITY_ON_BACK_PRESSED: usize = 15;
pub const VIEW_TOUCH: usize = 16;
pub const KEYBOARD_READY: usize = 17;
// Service lifecycle fallbacks — used when a Service subclass doesn't
// declare a lifecycle method and the framework loop must fall back to
// the default (no-op) impl on `picodroid/app/Service`.
pub const SERVICE_ON_CREATE: usize = 18;
pub const SERVICE_ON_START_COMMAND: usize = 19;
pub const SERVICE_ON_BIND: usize = 20;
pub const SERVICE_ON_UNBIND: usize = 21;
pub const SERVICE_ON_DESTROY: usize = 22;
pub const EDIT_TEXT_EDITOR_ACTION: usize = 23;
pub const SNACKBAR: usize = 24;
pub const DATE_PICKER: usize = 25;
pub const TIME_PICKER: usize = 26;
pub const VIEW_SWIPE: usize = 27;
pub const SWIPE_REFRESH: usize = 28;
pub const LIST_VIEW_ITEM_CLICK: usize = 29;
pub const VIEW_FOCUS_CHANGE: usize = 30;
pub const NUMBER_PICKER_STEP: usize = 31;
/// `onRestart` — runs between onStop-state and onStart when an Activity
/// returns to the foreground after the one above it finished (Android's
/// stopped→restarted edge). Appended so earlier indices stay stable.
pub const ACTIVITY_ON_RESTART: usize = 32;
/// SeekBar press/release edges → `OnSeekBarChangeListener.onStartTrackingTouch`
/// / `onStopTrackingTouch`, fanned out by `fireTrackingTouch(boolean)`.
pub const SEEK_BAR_TRACKING: usize = 33;
/// Textarea content changes → `TextWatcher.afterTextChanged`, fanned out by
/// `EditText.fireTextChanged()` (which re-reads getText() itself).
pub const EDIT_TEXT_TEXT_CHANGED: usize = 34;
/// RadioButton checked changes — same CompoundButton fan-out as
/// CheckBox/Switch/ToggleButton; RadioGroup exclusion runs in Java.
pub const RADIO_BUTTON: usize = 35;
/// AlertDialog list-item clicks (setItems / setSingleChoiceItems /
/// setMultiChoiceItems) → `AlertDialog.fireItemClick(int position, boolean checked)`.
pub const ALERT_DIALOG_ITEM: usize = 36;
/// View long-press (LV_EVENT_LONG_PRESSED) → `View.fireLongClick()`.
pub const VIEW_LONG_CLICK: usize = 37;
/// `onActivityResult(int requestCode, int resultCode, Intent data)` — delivered
/// to the launching Activity when a for-result child finishes (before onRestart).
pub const ACTIVITY_ON_ACTIVITY_RESULT: usize = 38;
/// `Service.onRebind(Intent)` — a client rebinds after onUnbind returned true.
pub const SERVICE_ON_REBIND: usize = 39;
// A started Thread's task runs its whole Java life through this static
// bridge: `run()` by invokevirtual (subclass overrides work), the uncaught
// path, and the registry hand-back in `finally`.
pub const THREAD_RUN: usize = 40;
// The Activity callbacks go through `final` trampolines on Activity rather
// than by name on the app's class: the flat, descriptor-blind native lookup
// can tell neither `onCreate()` from `onCreate(Bundle)` nor find an override a
// base Activity class declares, and the trampoline's invokevirtual does both.
// Every `ACTIVITY_*` site above is such a trampoline too.
pub const ACTIVITY_SAVE_INSTANCE_STATE: usize = 41;
pub const ACTIVITY_RESTORE_INSTANCE_STATE: usize = 42;
// The Activity's key fallback, reached when no focused View consumed the
// edge: `performKeyEvent(KeyEvent)` runs Android's `KeyEvent.dispatch`
// (`onKeyDown` / `onKeyLongPress` / `onKeyUp` plus the tracking state) and
// returns `boolean`, so `input.rs` calls it through
// `invoke_instance_with_args_returning` rather than `invoke_lifecycle`.
pub const ACTIVITY_KEY_EVENT: usize = 43;
// A fired alarm is handed back to Java here: `AlarmManager.fireAlarm` builds
// the Intent and starts the Activity, so a framework delivery takes the same
// path an app's own `startActivity` does. Last, and multi-app only, which is
// where `AlarmManager` ships; the indices above it stay put either way.
#[cfg(has_multi_app)]
pub const ALARM_FIRE: usize = 44;
/// The link came up with an address or dropped:
/// `ConnectivityManager.fireLinkChange(boolean up)` fans out to the
/// registered `NetworkCallback`s (lifecycle::net_events). Present on every
/// board so the resolution test below covers it, and after `ALARM_FIRE`,
/// which is only there on multi-app boards.
pub const CONNECTIVITY_CHANGE: usize = if cfg!(has_multi_app) { 45 } else { 44 };
/// A scan finished or the station's state changed: `WifiManager.fireEvent()`
/// fans scan completion out to the registered `ScanResultsCallback`s
/// (lifecycle::net_events). Present on every board, like the one above.
pub const WIFI_EVENT: usize = CONNECTIVITY_CHANGE + 1;
/// A bind's IBinder on its way to the app: the static
/// `Context.dispatchServiceConnected(conn, service, binder)` builds the
/// `ComponentName` and calls `conn.onServiceConnected` in bytecode, where an
/// interface call finds a callback a base class declares (the flat native
/// lookup found only the connection's own class).
pub const SERVICE_CONNECTED: usize = WIFI_EVENT + 1;
/// A dialog the framework dismissed itself (BACK): `AlertDialog.fireDismiss()`
/// runs the Java `OnDismissListener` for widgets already torn down natively.
pub const ALERT_DIALOG_DISMISS: usize = WIFI_EVENT + 2;
/// A snackbar's timeout took it down: `Snackbar.fireDismiss()` lets the Java
/// side's showing list go of a bar the frame tick already deleted.
pub const SNACKBAR_DISMISS: usize = WIFI_EVENT + 3;
/// The system broadcasts due this frame, as one bitmask:
/// `BroadcastReceiver.fireSystem(int mask)` builds the Intents and fans them
/// out to the registered receivers (lifecycle::broadcast_events;
/// docs/designs/broadcasts-2026-10.md).
pub const BROADCAST: usize = WIFI_EVENT + 4;
/// A broadcast alarm fired (`PendingIntent.getBroadcast`):
/// `BroadcastReceiver.fireAlarm(receiverClass, action, k0, v0, k1, v1)`
/// instantiates the receiver class or dispatches the action. Multi-app only,
/// like `ALARM_FIRE`, and last for the same reason.
#[cfg(has_multi_app)]
pub const ALARM_BROADCAST: usize = WIFI_EVENT + 5;
/// A manifest receiver's turn, in a headless run of its package:
/// `BroadcastReceiver.fireManifest(receiverClass, mask)` instantiates the
/// class and hands it one Intent per action bit. Multi-app only.
#[cfg(has_multi_app)]
pub const MANIFEST_BROADCAST: usize = WIFI_EVENT + 6;
/// A custom ViewGroup's widget changed size: `ViewGroup.fireLayout()` queues
/// its Java `onLayout` (lifecycle::widget_events::dispatch_layout_requests).
/// Present on every board, after the two multi-app rows.
pub const VIEW_GROUP_LAYOUT: usize = if cfg!(has_multi_app) {
    WIFI_EVENT + 7
} else {
    WIFI_EVENT + 5
};
/// Memory is short: `Context.fireTrimMemory(level)` fans `onTrimMemory` /
/// `onLowMemory` out to the Application, every Activity and every Service
/// (lifecycle::trim_memory). Present on every board.
pub const TRIM_MEMORY: usize = VIEW_GROUP_LAYOUT + 1;
/// A `ListView` scrolled or changed size: `ListView.fireScroll()` slides its
/// window of rows (lifecycle::widget_events::dispatch_list_view_scrolls).
/// Present on every board.
pub const LIST_VIEW_SCROLL: usize = TRIM_MEMORY + 1;

/// `(original_framework_class, fire_method)` pairs. Order must match the
/// index constants above.
pub const DISPATCH_SITES: &[(&str, &str)] = &[
    (c::picodroid_view_View, m::fireClick),
    (c::picodroid_widget_CompoundButton, m::fireCheckedChanged),
    (c::picodroid_widget_CompoundButton, m::fireCheckedChanged),
    (c::picodroid_widget_CompoundButton, m::fireCheckedChanged),
    (c::picodroid_widget_SeekBar, m::fireProgressChanged),
    (c::picodroid_widget_Spinner, m::fireItemSelected),
    (c::picodroid_view_View, m::fireKey),
    // Main-executor + background-pool drain invoke this static bridge,
    // which then calls `r.run()` via bytecode so lambda proxies resolve
    // through the interpreter's invokeinterface path.
    (c::picodroid_concurrent_AppExecutors, m::dispatchRunnable),
    (c::picodroid_app_AlertDialog, m::fireButtonClick),
    (c::picodroid_app_Activity, m::performCreate),
    (c::picodroid_app_Activity, m::performStart),
    (c::picodroid_app_Activity, m::performResume),
    (c::picodroid_app_Activity, m::performPause),
    (c::picodroid_app_Activity, m::performStop),
    (c::picodroid_app_Activity, m::performDestroy),
    (c::picodroid_app_Activity, m::performBackPressed),
    (c::picodroid_view_View, m::fireTouch),
    (c::picodroid_widget_Keyboard, m::fireReady),
    (c::picodroid_app_Service, m::onCreate),
    (c::picodroid_app_Service, m::onStartCommand),
    (c::picodroid_app_Service, m::onBind),
    (c::picodroid_app_Service, m::onUnbind),
    // The destroy enters `Service.performDestroy`, a final trampoline, so an
    // `onDestroy` a base class declares is found and the Service leaves the
    // component-callback set; the other Service sites still go by name.
    (c::picodroid_app_Service, m::performDestroy),
    (c::picodroid_widget_EditText, m::fireEditorAction),
    (c::picodroid_widget_Snackbar, m::fireActionClick),
    (c::picodroid_widget_DatePicker, m::fireDateChanged),
    (c::picodroid_widget_TimePicker, m::fireTimeChanged),
    (c::picodroid_view_View, m::fireSwipe),
    (c::picodroid_widget_SwipeRefreshLayout, m::fireRefresh),
    (c::picodroid_widget_ListView, m::fireItemClick),
    (c::picodroid_view_View, m::fireFocusChange),
    (c::picodroid_widget_NumberPicker, m::fireStep),
    (c::picodroid_app_Activity, m::performRestart),
    (c::picodroid_widget_SeekBar, m::fireTrackingTouch),
    (c::picodroid_widget_EditText, m::fireTextChanged),
    (c::picodroid_widget_CompoundButton, m::fireCheckedChanged),
    (c::picodroid_app_AlertDialog, m::fireItemClick),
    (c::picodroid_view_View, m::fireLongClick),
    (c::picodroid_app_Activity, m::performActivityResult),
    (c::picodroid_app_Service, m::onRebind),
    (c::java_lang_Thread, m::runWrapper),
    (c::picodroid_app_Activity, m::performSaveInstanceState),
    (c::picodroid_app_Activity, m::performRestoreInstanceState),
    (c::picodroid_app_Activity, m::performKeyEvent),
    #[cfg(has_multi_app)]
    (c::picodroid_app_AlarmManager, m::fireAlarm),
    (c::picodroid_net_ConnectivityManager, m::fireLinkChange),
    (c::picodroid_net_wifi_WifiManager, m::fireEvent),
    (c::picodroid_content_Context, m::dispatchServiceConnected),
    (c::picodroid_app_AlertDialog, m::fireDismiss),
    (c::picodroid_widget_Snackbar, m::fireDismiss),
    (c::picodroid_content_BroadcastReceiver, m::fireSystem),
    #[cfg(has_multi_app)]
    (c::picodroid_content_BroadcastReceiver, m::fireAlarm),
    #[cfg(has_multi_app)]
    (c::picodroid_content_BroadcastReceiver, m::fireManifest),
    (c::picodroid_view_ViewGroup, m::fireLayout),
    (c::picodroid_content_Context, m::fireTrimMemory),
    (c::picodroid_widget_ListView, m::fireScroll),
];

#[cfg(test)]
mod tests {
    use super::*;
    use pico_jvm::class_file::ClassFile;

    /// Regression guard for the `--shrink`-breaks-callbacks bug (commit
    /// eba57c3). For every dispatch site, assert that
    /// the site's class name is the name of a loaded framework
    /// class *and* that class declares the expected `fire*` method.
    /// Run under both `PICODROID_SHRINK=0` and `PICODROID_SHRINK=1` (see
    /// `scripts/test.sh`).
    #[test]
    fn every_site_resolves_under_active_shrink_map() {
        let classes: Vec<ClassFile> = crate::framework_classes::class_files();

        for &(orig, method) in DISPATCH_SITES {
            let shrunk = orig;
            let cf = classes
                .iter()
                .find(|cf| cf.class_name() == Some(shrunk.as_bytes()))
                .unwrap_or_else(|| {
                    panic!(
                        "dispatch site '{orig}' -> shrunk '{shrunk}': no loaded \
                         framework class matches (would silently drop every callback \
                         at runtime — check `shrink_class` table and framework build)"
                    )
                });
            let has_method = cf
                .methods()
                .iter()
                .any(|m| cf.method_name(m) == Some(method.as_bytes()));
            assert!(
                has_method,
                "'{shrunk}' (from '{orig}') is missing method '{method}' — \
                 `lifecycle::dispatch_*` would fail MethodNotFound at runtime"
            );
        }
    }
}
