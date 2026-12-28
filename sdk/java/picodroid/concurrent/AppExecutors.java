// SPDX-License-Identifier: GPL-3.0-only
package picodroid.concurrent;

import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;

/**
 * The executors the framework itself owns, for code with no {@code Context} at hand. No Android or
 * JDK counterpart: on Android the main thread's executor is {@code Context.getMainExecutor()} (here
 * too), and the shared background pool and the main thread's timer are what an app's own {@code
 * AppExecutors} class usually wraps. For a pool of its own an app uses {@link Executors}.
 */
public final class AppExecutors {
  private AppExecutors() {}

  /** The UI thread's executor: {@code execute} posts to the main loop ("runOnUiThread"). */
  public static native Executor mainExecutor();

  /**
   * The framework's shared background pool, whose workers are already running: no thread to pay
   * for, unlike an {@link ExecutorService} from {@link Executors}.
   */
  public static native Executor backgroundExecutor();

  /**
   * A {@link ScheduledExecutorService} whose tasks run on the <em>main</em> thread: what {@code
   * Handler.postDelayed} is for on Android. The runtime's frame tick posts each task when it is
   * due, so it costs no task stack and may touch widgets, and a task that blocks stalls the UI.
   * Call {@code shutdownNow()} when the owner goes away (an Activity's {@code onDestroy}), or the
   * tasks keep running against it.
   */
  public static ScheduledExecutorService mainScheduledExecutor() {
    return new MainScheduledExecutor();
  }

  /**
   * Bridge invoked by the Rust-side drain of the main queue / background pool. Called directly via
   * {@code Jvm::invoke_static_with_args} with the queued Runnable as the single argument; routes
   * through {@code invokeinterface} bytecode so lambda proxies (which store their target method in
   * Rust-side metadata, not in a real vtable entry under {@code java/lang/Runnable}) resolve
   * correctly.
   */
  static void dispatchRunnable(Runnable r) {
    if (r != null) {
      r.run();
    }
  }
}
