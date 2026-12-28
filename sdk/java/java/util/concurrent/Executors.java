// SPDX-License-Identifier: GPL-3.0-only
package java.util.concurrent;

import picodroid.concurrent.AppExecutors;

/**
 * Mirrors {@code java.util.concurrent.Executors}: the pools an app creates and owns. The
 * framework's own executors (the main thread, the shared background pool) are {@link
 * AppExecutors}'.
 */
public final class Executors {
  private Executors() {}

  /**
   * A pool of {@code nThreads} worker {@link Thread}s over an unbounded FIFO queue. Each worker
   * costs a task stack (16 KiB on the RP family); prefer {@link AppExecutors#backgroundExecutor()}
   * for occasional work.
   */
  public static ExecutorService newFixedThreadPool(int nThreads) {
    if (nThreads <= 0) {
      throw new IllegalArgumentException("nThreads <= 0");
    }
    return new ThreadPoolExecutor(nThreads);
  }

  /** A single worker thread over an unbounded FIFO queue — tasks run strictly in order. */
  public static ExecutorService newSingleThreadExecutor() {
    return new ThreadPoolExecutor(1);
  }

  /**
   * A {@link ScheduledExecutorService} for delayed and periodic tasks on a thread of its own: its
   * tasks may block, and must not touch views. The thread costs a task stack (16 KiB on the RP
   * family) until {@code shutdown()}; for a timer that runs on the main thread and costs none, use
   * {@link AppExecutors#mainScheduledExecutor()}.
   */
  public static ScheduledExecutorService newSingleThreadScheduledExecutor() {
    return new ScheduledThreadPoolExecutor();
  }
}
