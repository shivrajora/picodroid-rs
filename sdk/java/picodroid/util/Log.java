// SPDX-License-Identifier: GPL-3.0-only
package picodroid.util;

/**
 * API for sending log output, mirroring {@code android.util.Log}: the {@link #v}/{@link #d}/{@link
 * #i}/{@link #w}/{@link #e} severity ladder plus {@link #wtf}, each with a {@code Throwable}
 * overload that appends the throwable's message.
 *
 * <p>On hardware the level maps to the matching defmt severity (RTT viewers can filter on it); the
 * simulator prints every level in the same {@code [Tag] message} line format.
 */
public class Log {
  public static native int v(String tag, String msg);

  public static native int d(String tag, String msg);

  public static native int i(String tag, String msg);

  public static native int w(String tag, String msg);

  public static native int e(String tag, String msg);

  /**
   * What a Terrible Failure: a condition that should never happen. Logs at error severity —
   * picodroid has no separate ASSERT channel.
   */
  public static int wtf(String tag, String msg) {
    return e(tag, msg);
  }

  public static int v(String tag, String msg, Throwable tr) {
    return v(tag, append(msg, tr));
  }

  public static int d(String tag, String msg, Throwable tr) {
    return d(tag, append(msg, tr));
  }

  public static int i(String tag, String msg, Throwable tr) {
    return i(tag, append(msg, tr));
  }

  public static int w(String tag, String msg, Throwable tr) {
    return w(tag, append(msg, tr));
  }

  public static int e(String tag, String msg, Throwable tr) {
    return e(tag, append(msg, tr));
  }

  public static int wtf(String tag, String msg, Throwable tr) {
    return e(tag, append(msg, tr));
  }

  private static String append(String msg, Throwable tr) {
    if (tr == null) {
      return msg;
    }
    String m = tr.getMessage();
    return m == null ? msg : msg + ": " + m;
  }
}
