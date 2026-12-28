---
title: "Services & DI"
description: "Service / ServiceConnection / Notification / IBinder, AlarmManager / PendingIntent, plus dependency injection: compile-time @Inject / @Singleton, @Module / @Provides, @ApplicationContext, Provider / Lazy, and the manual DI components."
---

Picodroid mirrors the Android `Service` shape closely enough that an Android developer can pick it up without re-learning the pattern, but pares the lifecycle down to what fits on a Pico: no Binder IPC, no remote services, no system-process dispatch.

## `picodroid.app.Service`

A long-running background component with a lifecycle independent of any `Activity`. It extends `Context`, as on Android, so `getSystemService`, `getSharedPreferences`, `startService` and `bindService` are available on `this`; `getApplication()` returns the app's `Application` (`null` when the manifest names none). Its callbacks run on the main thread, as on Android: hand blocking work to a [`Thread`](/api/system/#javalangthread) or an [executor](/api/system/#picodroidconcurrentappexecutors). The framework instantiates it, so it needs a public no-arg constructor. Subclass it in your app:

```java
package myapp;

import picodroid.app.Service;
import picodroid.os.IBinder;
import picodroid.content.Intent;
import picodroid.util.Log;

public class CounterService extends Service {
    private int count;
    private final LocalBinder binder = new LocalBinder();

    @Override
    public void onCreate() {
        binder.service = this;          // wire the handle up front
        Log.i("CounterService", "onCreate");
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        count++;
        Log.i("CounterService", "tick=" + count);
        return Service.START_STICKY;    // return value is ignored on picodroid (see below)
    }

    @Override
    public IBinder onBind(Intent intent) {
        return binder;
    }

    @Override
    public void onDestroy() {
        Log.i("CounterService", "onDestroy");
    }

    // The LocalBinder pattern, as on Android: the Binder hands out a direct
    // reference to the service (single-process — there is no IPC stub generation).
    public class LocalBinder extends Binder {
        public CounterService getService() {
            return CounterService.this;
        }
    }
}
```

### Lifecycle

| Callback | When it fires |
|---|---|
| `onCreate()` | Once, the first time the service is started or bound. |
| `onStartCommand(Intent, int flags, int startId)` | Each call to `Context.startService()` (including repeats). `flags` is always `0` — `START_FLAG_REDELIVERY` / `START_FLAG_RETRY` describe redelivery after a process kill, which never happens on an MCU. The return value is **ignored** on picodroid — see the note below. |
| `onBind(Intent)` | First call to `Context.bindService()` for this service. Return an `IBinder` (typically a custom `LocalBinder`), or `null` to refuse binding (the default). Cached and reused across subsequent binds. |
| `onUnbind(Intent)` | Last bound client unbinds. Default returns `false`; return `true` to receive `onRebind` when a new client binds later. |
| `onRebind(Intent)` | A client binds again after `onUnbind` returned `true` (and the service was not destroyed in between). `onBind` is **not** called again — the cached `IBinder` is reused, matching Android's contract. |
| `onDestroy()` | Service is being torn down (last unbind + no `startService` keepalive, or explicit `stopService`). |
| `onTrimMemory(int level)` / `onLowMemory()` | Memory is short; the same signal an Activity gets (see [`Context`](#memory-pressure-ontrimmemory-registercomponentcallbacks)). |

On picodroid the OS never kills a running service, so `onStartCommand`'s return value has no runtime effect — `START_STICKY`, `START_NOT_STICKY` and `START_REDELIVER_INTENT` exist only for source-level Android compatibility, as do `START_FLAG_REDELIVERY` and `START_FLAG_RETRY`. Return `START_STICKY` by convention.

### Stopping from inside

| Method | What it does |
|---|---|
| `stopSelf()` | Stop this Service, as `stopService(new Intent(this, ThisService.class))` would. |
| `stopSelfResult(int startId)` | Stop only if `startId` is the one the most recent `onStartCommand` received: `true` and stopped, or `false` and still running because a newer start arrived. `startId` counts up per Service instance. |

As with `stopService`, a Service that is also bound lives until its last client unbinds.

### Limits

At most 8 Services and 16 bound connections at a time. A `bindService` past the sixteenth is dropped with a warning in the log, and its `onServiceConnected` never arrives.

## `picodroid.os.IBinder` and `picodroid.os.Binder`

`IBinder` is the **interface** of the object handed back from `onBind`; `Binder` is the class to
extend for it, as on Android. The LocalBinder pattern is a `Binder` subclass that hands out the
service (no IPC stub generation — `LocalBinder` is just a Java reference handed across
`bindService`):

```java
public class LocalBinder extends Binder {
    public CounterService getService() {
        return CounterService.this;
    }
}
```

Picodroid is single-process, so there is no AIDL / Messenger / true Binder IPC. Clients cast the
`IBinder` they receive back to your `LocalBinder` type and call `getService()`. A class that only
`implements IBinder` works too.

## `picodroid.app.Notification` and `startForeground`

A foreground service carries a notification while it runs. There is no idle or low-memory kill policy on an MCU, so "foreground" here is about the notification, not about survival. To opt in, build a `Notification` and call `startForeground` from `onStartCommand`:

```java
import picodroid.app.Notification;

@Override
public int onStartCommand(Intent intent, int flags, int startId) {
    Notification n = new Notification.Builder(this, "sensors")
        .setContentTitle("Logging sensors")
        .setContentText("ring buffer 0/256")
        .build();
    startForeground(NOTIFICATION_ID, n);
    return Service.START_STICKY;
}
```

`stopForeground(true)` removes the notification; `onDestroy` cancels it automatically. `Notification.Builder(Context, String channelId)` is Android's constructor; there is one notification slot and no channels, so the channel id is accepted and not used.

A `Notification` carries a title and a body, read back as on Android through `extras` (`notification.extras.getString(Notification.EXTRA_TITLE)`, `EXTRA_TEXT`). There are no channels, icons or tap intents.

:::note[Nothing is drawn yet]
The framework tracks one current notification and writes each post and cancel to the log — `[notification 1] Logging sensors: ring buffer 0/256` in the simulator, `[notif 1] …` over RTT. The on-screen banner is not implemented, so use a [`Toast`](/api/ui/#picodroidwidgettoast) or a view of your own for anything the user must see.
:::

### `picodroid.app.NotificationManager`

For notifications outside the foreground-service flow, post or cancel by ID through the
`NotificationManager`, from `getSystemService(Context.NOTIFICATION_SERVICE)`, as on Android. There is one notification slot, shared with `startForeground`: a post replaces whatever was current, and `cancel` does nothing unless its ID is the current one.

```java
import picodroid.app.Notification;
import picodroid.app.NotificationManager;
import picodroid.content.Context;

Notification n = new Notification.Builder(this, "uploads")
    .setContentTitle("Upload complete")
    .build();

NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
nm.notify(1, n);   // post under id 1
nm.cancel(1);      // dismiss it
```

## `picodroid.app.AlarmManager`

Multi-app boards only.

A `Service` keeps working while its app is up. An **alarm keeps working when it is not**:
the framework holds it outside every app's memory, and when it comes due it starts the app
that set it and delivers the alarm to one of its Activities. That is the difference worth
knowing — a thread that sleeps dies with the app, and pressing HOME tears the app down.

```java
import picodroid.app.AlarmManager;
import picodroid.app.PendingIntent;
import picodroid.content.Context;
import picodroid.content.Intent;

AlarmManager alarms = (AlarmManager) getSystemService(Context.ALARM_SERVICE);

PendingIntent operation = PendingIntent.getActivity(
    this, 0,
    new Intent(this, RingActivity.class).putExtra("alarm", 3),
    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);

alarms.setExact(AlarmManager.RTC_WAKEUP, System.currentTimeMillis() + 60_000, operation);
```

When it fires, `RingActivity` is started on top of whatever is showing, with that Intent and
its extras available from `getIntent()`. If the app was not running it is started first, and
the Activity lands on top of the app's own entry Activity.

### Setting and cancelling

| Method | What it does |
|---|---|
| `set(int type, long triggerAtMillis, PendingIntent operation)` | Schedule the operation. Identical to `setExact`: Android may batch a `set` to save power and there is no such trade to make here. |
| `setExact(int type, long triggerAtMillis, PendingIntent operation)` | Schedule the operation, replacing any alarm already set with an equal one. |
| `cancel(PendingIntent operation)` | Remove the alarm set with an equal operation. Cancelling one that is not set does nothing. |

`type` is one of `RTC_WAKEUP`, `RTC`, `ELAPSED_REALTIME_WAKEUP` or `ELAPSED_REALTIME`, with
Android's values; anything else, or a `null` operation, throws `IllegalArgumentException`. The `RTC` pair measures against `System.currentTimeMillis()`, the
`ELAPSED_REALTIME` pair against `SystemClock.elapsedRealtime()`. The `_WAKEUP` variants
differ from their partners only in whether they wake a sleeping device, and nothing here
suspends the JVM, so each pair behaves identically.

Setting the wall clock moves `RTC` alarms with it: one whose time has passed fires at the
next opportunity, as on Android. `ELAPSED_REALTIME` alarms are unaffected.

### Alarms live in RAM

A reset loses every alarm. So does a power cut, which on a board with no battery-backed
clock also loses the time itself — an alarm that survived would name an instant nothing
could compare against. **Re-register your alarms when your app starts**, the way an Android
app re-registers after `BOOT_COMPLETED`.

An uninstall forgets that app's alarms.

### Limits

| | |
|---|---|
| Alarms per app | 8 armed |
| Alarms in total | 12 |
| Extras per alarm | 2, `int` only, keys at most 15 characters |
| Target | an Activity class in your own app |

`setExact` throws `IllegalStateException` when the framework has no room. Everything else
is checked when the `PendingIntent` is built, which is where the mistake is.

### `picodroid.app.PendingIntent`

Two factories: `getActivity(Context, int requestCode, Intent, int flags)` starts the
Intent's Activity when the alarm fires, and `getBroadcast(Context, int requestCode, Intent,
int flags)` delivers it as a broadcast — to a new instance of the receiver class the Intent
names (`new Intent(this, AlarmReceiver.class)`, Android's alarm-clock idiom), or to the
receivers registered for its action. When a broadcast alarm fires while the app is not
running, the app is started first, so a receiver registered in `Application.onCreate` hears
an action. There is no `getService`: a receiver starts a Service as easily.

Two operations are **equal** when their kind, request code and target match; the extras
are not part of the identity, exactly as on Android. Equal operations replace one another on
`setExact` and match on `cancel`, so a request code per alarm is how an app keeps several
apart:

```java
// One operation per alarm, so re-planning one leaves the others alone.
PendingIntent operation(int alarmId, long dueAtMillis) {
  return PendingIntent.getActivity(this, alarmId,
      new Intent(this, RingActivity.class).putExtra("alarm", alarmId),
      PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
}
```

`cancel()` on a `PendingIntent` removes the alarm set with it, as `AlarmManager.cancel(operation)` does. The limits are constants on the class: `PendingIntent.MAX_EXTRAS` (2) and `PendingIntent.MAX_KEY_LENGTH` (15).

`FLAG_NO_CREATE` returns `null` without creating anything. `FLAG_UPDATE_CURRENT`,
`FLAG_CANCEL_CURRENT`, `FLAG_ONE_SHOT`, `FLAG_IMMUTABLE` and `FLAG_MUTABLE` are accepted and
ignored: a set always replaces by identity, and every alarm is consumed when it fires.

`getActivity` throws `IllegalArgumentException` if the Intent names no Activity class,
targets another package, carries more than two extras, carries an extra that is not an
`int`, or carries a key longer than 15 characters. Rejecting a `String` extra rather than
dropping it is deliberate — a silent drop would surface a tick later, in another Activity,
as an extra that was never there.

### A worked example

`examples/alarmdemo` is the whole cycle in three small classes: it arms an alarm, leaves for
the launcher, and is started again to receive it. `examples/picoclock` is the real use —
one operation per alarm slot, re-planned whenever the alarms change.

## `picodroid.content.Context` — start / bind / stop

The `Context` (your `Application`, an `Activity`, or another `Service`) drives the service lifecycle:

```java
import picodroid.content.ComponentName;
import picodroid.content.Intent;
import picodroid.content.ServiceConnection;
import picodroid.os.IBinder;

Intent i = new Intent(this, CounterService.class);

// Fire-and-forget: invokes onStartCommand
startService(i);

// Bind: invokes onBind, then onServiceConnected on the next frame
ServiceConnection conn = new ServiceConnection() {
    @Override
    public void onServiceConnected(ComponentName name, IBinder service) {
        CounterService s = ((CounterService.LocalBinder) service).getService();
        // call s.someMethod() ...
    }

    @Override
    public void onServiceDisconnected(ComponentName name) {
        // last unbind, owning Activity destroyed, or app exit — drop the reference
    }
};
bindService(i, conn, BIND_AUTO_CREATE);

unbindService(conn);
stopService(i);
```

`bindService(Intent, ServiceConnection, int flags)` and the two `ServiceConnection` callbacks have
Android's signatures. `flags` is accepted for source compatibility: every binding creates the
service if it isn't running, which is what `Context.BIND_AUTO_CREATE` asks for. It returns `false`
when the Intent names no class of this app, and the connection then hears nothing. The
`ComponentName` the callbacks receive names the Service's package and class.
`onServiceConnected` arrives one frame after the bind ran `onBind`, as on Android, where it is a
message on the main looper: the connect-time refresh most apps do there gets a frame of its own
instead of sharing one with the Service's `onCreate`. `onServiceDisconnected` is Android's
"the service's process died" callback: it is not called for the app's own `unbindService`, nor for
a connection an Activity left bound when it finished (the framework unbinds it silently, as Android
does), and since every Service runs in the app's own process no path delivers it today. The
callbacks are ordinary interface calls, so a connection may inherit them from a base class.

An explicit Intent is Android's `new Intent(Context, Class)`; there is no one-argument form.

A binding belongs to the Activity that made it and is released when that Activity is destroyed. `onServiceConnected` is delivered only while that Activity is still the one on top: if another Activity covered it before the callback's turn came, the callback is skipped. A binding made from an `Application` has no such owner. One divergence from Android: a binding made from inside a `Service` is owned by the foreground Activity at the time of the call, so it is released when that Activity finishes, not when the Service is destroyed.

### Memory pressure: `onTrimMemory`, `registerComponentCallbacks`

`Activity`, `Application` and `Service` implement `ComponentCallbacks2`; anything else joins
through `registerComponentCallbacks(ComponentCallbacks)` / `unregisterComponentCallbacks`, which
are app-wide and delivered through `Application.onTrimMemory` / `onLowMemory` (an Application
override calls `super`). The framework sends `onTrimMemory(TRIM_MEMORY_RUNNING_CRITICAL)` when
the LVGL pool is below an eighth free or the native heap below a sixteenth: once per episode
between frames, and at an Activity launch before it destroys a covered Activity to make room.
`onLowMemory` follows when that destruction is about to happen anyway. Order is Android's: the
Application, every live Activity in creation order, every live Service.

```java
public class Gallery extends Activity {
  private LinearLayout thumbnails;   // rebuilt from the model when needed

  @Override
  public void onTrimMemory(int level) {
    if (level >= TRIM_MEMORY_RUNNING_CRITICAL) {
      thumbnails.removeAllViews();   // back to the pool; the covered screen below survives
    }
  }
}
```

What helps is what returns memory: views removed from a tree go back to the LVGL pool at once;
Java objects dropped stop the JVM growing but the JVM keeps the native memory it has. The other
levels (`UI_HIDDEN`, `BACKGROUND`, …) are constants that never arrive, since one app runs at a
time; `onConfigurationChanged` is never called.

### System services

`getSystemService(String name)` returns the manager for a name, or `null` for a name it does not know:

| Constant | Returns |
|---|---|
| `Context.SENSOR_SERVICE` | [`SensorManager`](/api/sensors/#picodroidhardwaresensormanager) |
| `Context.NOTIFICATION_SERVICE` | [`NotificationManager`](#picodroidappnotificationmanager) |
| `Context.ALARM_SERVICE` | [`AlarmManager`](#picodroidappalarmmanager) (multi-app boards) |
| `Context.STORAGE_STATS_SERVICE` | [`StorageStatsManager`](/api/storage/#picodroidappusagestoragestatsmanager) (multi-app boards) |
| `Context.CONNECTIVITY_SERVICE` | [`ConnectivityManager`](/api/networking/#network-status) |
| `Context.WIFI_SERVICE` | [`WifiManager`](/api/networking/#wifi) |

`Context` also carries `getPackageManager()` and `getPackageName()` ([system](/api/system/#picodroidcontentpmpackagemanager)), `getResources()` / `getString(int)` / `getColor(int)`, `getSharedPreferences(String, int)` and the private-file methods ([storage](/api/storage/#context--private-files)).

### Broadcasts: `BroadcastReceiver`, `IntentFilter`, `registerReceiver`, `sendBroadcast`

Android's broadcast model, in the app: register a `BroadcastReceiver` with an `IntentFilter`
of the actions it wants and it hears them in `onReceive(Context, Intent)` on the main thread,
between frames, until `unregisterReceiver`. Register in `onResume` / `onStart` and unregister
in the matching callback, as on Android; an Activity destroyed with a receiver still
registered has it unregistered for it, with Android's "has leaked IntentReceiver" warning.

```java
private final BroadcastReceiver tick = new BroadcastReceiver() {
  @Override public void onReceive(Context context, Intent intent) {
    if (Intent.ACTION_TIME_TICK.equals(intent.getAction())) { showTime(); }
  }
};

@Override public void onResume() {
  super.onResume();
  IntentFilter filter = new IntentFilter(Intent.ACTION_TIME_TICK);
  filter.addAction(Intent.ACTION_TIME_CHANGED);
  filter.addAction(Intent.ACTION_TIMEZONE_CHANGED);
  registerReceiver(tick, filter);        // or (tick, filter, Context.RECEIVER_NOT_EXPORTED)
}

@Override public void onPause() {
  unregisterReceiver(tick);
  super.onPause();
}
```

The system actions, with Android's string values: `Intent.ACTION_TIME_TICK` at every minute
change (registered receivers only, as on Android); `ACTION_TIME_CHANGED` when the clock was
set — by Settings, by an app, or by the platform's time service when the network moved it by
two seconds or more; `ACTION_TIMEZONE_CHANGED` with `EXTRA_TIMEZONE`; `ACTION_SCREEN_OFF` /
`ACTION_SCREEN_ON` as the panel dozes and wakes. On a network board, `WifiManager`'s
`SUPPLICANT_STATE_CHANGED_ACTION` (`EXTRA_NEW_STATE`, a `SupplicantState` via
`getParcelableExtra`; `EXTRA_SUPPLICANT_ERROR` after a rejected join),
`NETWORK_STATE_CHANGED_ACTION` and `SCAN_RESULTS_AVAILABLE_ACTION`, and `ConnectivityManager`'s
`CONNECTIVITY_ACTION` with `EXTRA_NO_CONNECTIVITY`. Several arriving in one frame are delivered
in that order, a clock set before the tick that follows it.

`sendBroadcast(Intent)` is an app's own broadcast: asynchronous (the receivers run one
main-thread turn later), to the receivers registered for the Intent's action, or to a new
instance of the receiver class it names. One app runs at a time, so a broadcast never leaves
the app, `setPackage` is refused, and `RECEIVER_EXPORTED` changes nothing.

**Limits and omissions.** At most 8 receivers registered per app and 8 actions per filter
(`IllegalStateException` beyond). A receiver that throws is logged and the round goes on —
Android would crash the app. Not here: ordered and sticky broadcasts (`sendOrderedBroadcast`,
`abortBroadcast`, `setResult*`, `isInitialStickyBroadcast`), `goAsync` (do slow work on a
`Thread`), `peekService`, data/type/category matching. Manifest
receivers exist for the boot-time actions only — see [the manifest](/reference/manifest/) —
and for explicit targets. `LocalBroadcastManager` is not needed: every broadcast is local.

### Starting another app

On a multi-app board an Intent can name a package instead of a class: `new Intent().setPackage("com.example.weather")`, or `getPackageManager().getLaunchIntentForPackage(...)`. `startActivity` with such an Intent ends the current app and starts that one; a package that is not installed throws `ActivityNotFoundException`. See the [launcher guide](/guides/launcher/).

## Dependency injection: `@Inject` / `@Singleton`

Picodroid ships a compile-time DI framework in the Dagger/Hilt shape. Annotate constructors, fields and methods with JSR-330's `javax.inject.Inject`, scope app-wide objects with `javax.inject.Singleton`, and the build generates the wiring. Nothing is resolved at runtime — pico-jvm has no reflection and drops annotations from class files — so the only thing that reaches the device is ordinary generated Java.

```java
import javax.inject.Inject;
import javax.inject.Singleton;
import picodroid.os.Bundle;

@Singleton
public class SensorRepository {
  @Inject
  public SensorRepository(Formatter formatter) { /* ... */ }   // constructor injection
}

public class Formatter {
  @Inject
  public Formatter() {}
}

public class HomeActivity extends Activity {
  @Inject SensorRepository repo;      // field injection — set before onCreate()
  @Inject Formatter formatter;

  @Override
  protected void onCreate(Bundle savedInstanceState) {
    super.onCreate(savedInstanceState);
    // repo and formatter are already populated
  }
}
```

What the build does:

- Every class with an `@Inject` constructor gets a generated `Foo_Factory` with `public static Foo get()`. Unscoped classes yield a fresh instance per injection; a `@Singleton` class yields one instance per process, created lazily on first use and held in a static field (a GC root shared by every thread).
- Every class with `@Inject` fields or methods gets a generated `Foo_MembersInjector`. Superclass members are injected first, then fields, then methods, each in declaration order.
- **Framework-owned components — `Application`, `Activity`, `Service` — are injected automatically** right after construction and before `onCreate()`, like Hilt's `@AndroidEntryPoint`. They keep their no-arg constructor; use field or method injection there.
- Anything else is pulled from the graph with `Foo_Factory.get()`, the equivalent of a Dagger component accessor (see `Message_Factory.get()` in `injectdemo`).
- Types that cannot carry an `@Inject` constructor — SDK classes, interfaces, abstract types — are bound by `@Provides` methods on a `@Module` class (`picodroid.di.Module` / `picodroid.di.Provides`, the `dagger.Module` / `dagger.Provides` counterparts). Every `@Module` in the app is installed automatically; there is no `@Component` to declare. Methods may be `static` (preferred) or instance methods on a module with a no-arg constructor (the module is then created once, lazily); parameters are injected like constructor parameters; `@Singleton` on the method scopes the value. Each method becomes a generated `Mod_ProvideFooFactory`.

  ```java
  @Module
  public final class AppModule {
    @Provides @Singleton
    static SharedPreferences providePrefs(@ApplicationContext Context context) {
      return context.getSharedPreferences("app", Context.MODE_PRIVATE);
    }

    @Provides
    static Greeter provideGreeter(Clock clock) { return new FriendlyGreeter(clock); }
  }
  ```

- **The application `Context` and the `Application` are bound by the framework**, as in Hilt: inject `@ApplicationContext Context` (`picodroid.di.ApplicationContext`, the counterpart of `dagger.hilt.android.qualifiers.ApplicationContext`) or `picodroid.app.Application` as a `@Provides` parameter, an `@Inject` constructor or method parameter, or an `@Inject` field. Both are the app's `Application`, which lives as long as the graph's singletons, so a `@Singleton` may hold it. An unqualified `Context` is not bound (a compile error that names `@ApplicationContext`, as Hilt's missing-binding error does): an `Activity` Context would leak into the singletons. Neither may be wrapped in `Provider` / `Lazy`, rebound by a `@Provides` method, or replaced by the app's own subclass (inject `Application` and cast). An app whose manifest names no `Application` class gets a bare `picodroid.app.Application`, made on first use, so the injected value is never `null`; Android always has one.
- `javax.inject.Provider<T>` and `picodroid.di.Lazy<T>` (the `dagger.Lazy` counterpart) can be injected anywhere a `T` can. A `Provider` hands out a fresh instance per `get()` for unscoped types (the one instance for a `@Singleton`) and constructs nothing until called; a `Lazy` calls the factory once and memoizes. Both break dependency cycles, since neither constructs anything at injection time. They are generated on demand as `T_Provider` / `T_Lazy`.

Rules the compiler enforces — each violation is a compile error that says why:

- One `@Inject` constructor per class, never on an abstract class or on an `Application` / `Activity` / `Service` subclass (the framework constructs those with the no-arg constructor).
- `@Inject` fields must be non-private, non-final and non-static; the injector lives in the same package, so package-private is the idiom. `@Inject` methods must be non-private, non-static, non-abstract and non-generic.
- Every dependency must have exactly one binding in the app — an `@Inject` constructor on a concrete, non-generic class, or one `@Provides` method — optionally wrapped in one `Provider<T>` / `Lazy<T>`. A type bound twice is an error. Parameterized types (other than the two wrappers), qualifiers other than `@ApplicationContext` (`javax.inject.Qualifier` exists, and a custom one is a compile error) and `@Binds` are not supported yet.
- No dependency cycles through direct constructor or member edges; break one with `Provider<T>` or `Lazy<T>`.
- An `@Inject` field's name must not be reused anywhere in its superclass or subclass chain: pico-jvm resolves instance fields by name only.
- `@Singleton` is the only scope; it goes on a class with an `@Inject` constructor or on a `@Provides` method. `@Provides` methods must live in a `@Module`, be non-private and non-abstract, return a class or interface type, and have unique names within the module; a module cannot itself have an `@Inject` constructor or members.

Divergences worth knowing: the annotations have `SOURCE` retention (JSR-330 says `RUNTIME`), so using them adds nothing to the PAPK; the generated classes ship inside the PAPK and cost about 20 B of RAM each at boot plus their metadata when first touched, and no firmware flash at all. Design, generated-code contract and roadmap: `docs/designs/inject-annotations-2026-08.md`. End-to-end example: [`examples/injectdemo/`](https://github.com/shivrajora/picodroid-rs/tree/main/examples/injectdemo); `picoenvmon` uses it throughout.

Kotlin apps get the same processor through kapt (`picodroid-papk-kotlin` applies it; nothing to configure). The shapes that work: `@Inject lateinit var` for fields (a `lateinit` property has a public backing field; a plain `var`/`val` has a private one and is rejected), `@Inject constructor(...)`, `@Singleton` on the class, a `@Module object` whose `@Provides` methods are `@JvmStatic` (the static path), and a `@Module class` for instance `@Provides` methods. Avoid `@Provides` in a `companion object` (kotlinc emits the method twice, so one copy is always a stray outside the module), `@Module object` methods without `@JvmStatic` (the object's constructor is private, which the instance path rejects), `inner class`, and `kotlin.Lazy` — import `picodroid.di.Lazy`. Kotlin twin of the example: [`examples/injectdemo_kt/`](https://github.com/shivrajora/picodroid-rs/tree/main/examples/injectdemo_kt).

## Manual DI: `ApplicationComponent` / `ActivitySingletonComponent`

The hand-written shape is for apps that want an explicit graph with no generated code:

```java
import picodroid.di.ApplicationComponent;
import picodroid.di.ActivitySingletonComponent;

public final class EnvAppComponent extends ApplicationComponent {
    private final SensorRepository repo = new SensorRepository(/* ... */);
    public SensorRepository sensorRepository() { return repo; }
}

public final class HomeActivityComponent extends ActivitySingletonComponent {
    private final HomeViewModel vm;
    public HomeActivityComponent() {                       // no-arg constructor
        EnvAppComponent app = (EnvAppComponent) app();    // app() resolves the ApplicationComponent
        this.vm = new HomeViewModel(app.sensorRepository());
    }
    public HomeViewModel viewModel() { return vm; }
}
```

`ApplicationComponent` is process-singleton — its constructor stores itself, and `ApplicationComponent.current()` (or the protected `app()` accessor inside an `ActivitySingletonComponent`) returns it. `ActivitySingletonComponent` has a no-arg constructor that grabs `current()` for you; it is per-Activity-instance and recreated on every `onCreate`. Construct your `ApplicationComponent` once in `Application.onCreate()` and your `ActivitySingletonComponent` in each `Activity.onCreate()`.

This pattern keeps the dependency graph explicit, statically typed, and visible in the source — no reflection, no codegen, no startup cost.

The two styles mix: an `ApplicationComponent` subclass can itself be a `@Singleton` with an `@Inject` constructor, which makes it injectable while `ApplicationComponent.current()` serves the hand-written call sites (`LegacyComponent` in `injectdemo`).

See [`examples/servicedemo/`](https://github.com/shivrajora/picodroid-rs/tree/main/examples/servicedemo) for the full Service v1 lifecycle in one non-UI run, and [`examples/picoenvmon/`](https://github.com/shivrajora/picodroid-rs/tree/main/examples/picoenvmon) for `@Inject` / `@Singleton` in production-shape code.
