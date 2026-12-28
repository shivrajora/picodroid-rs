// SPDX-License-Identifier: GPL-3.0-only
package picodroid.view;

import picodroid.annotation.Hide;

public class MotionEvent {
  public static final int ACTION_DOWN = 0;
  public static final int ACTION_UP = 1;
  public static final int ACTION_MOVE = 2;

  /** The gesture went to another view, as when a list starts to scroll under the finger. */
  public static final int ACTION_CANCEL = 3;

  /**
   * Not in Android: a synthetic event at LVGL's long-press threshold, while the finger is still
   * down. It is how {@link GestureDetector} calls {@code onLongPress} when it has no timer; outside
   * the range of Android's actions, so a listener's {@code switch} passes over it.
   */
  @Hide("GestureDetector.OnGestureListener.onLongPress")
  public static final int ACTION_LONG_PRESS = 0x100;

  // View-relative coordinates (Android's getX/getY): the touch point offset
  // by the receiving view's top-left.
  private int action;
  private int x;
  private int y;

  /** Tick-clock millis at the moment LVGL emitted this event. Used for fling velocity. */
  private long eventTime;

  // Screen-absolute coordinates (Android's getRawX/getRawY). Declared AFTER
  // eventTime so the action/x/y/eventTime field slots (0-4; the long takes
  // two) the native dispatcher writes by index stay put; rawX/rawY are
  // slots 5/6 (crates/picodroid-core/src/graphics/fields.rs).
  private int rawX;
  private int rawY;

  MotionEvent(int action, int x, int y, long eventTime) {
    this.action = action;
    this.x = x;
    this.y = y;
    this.eventTime = eventTime;
  }

  /**
   * Mirrors {@code android.view.MotionEvent#obtain(long, long, int, float, float, int)}: an event
   * made by hand, for a test or a synthetic gesture. {@code x} / {@code y} serve as the raw
   * coordinates too; {@code downTime} and {@code metaState} are accepted and dropped.
   */
  public static MotionEvent obtain(
      long downTime, long eventTime, int action, float x, float y, int metaState) {
    MotionEvent e = new MotionEvent(action, (int) x, (int) y, eventTime);
    e.rawX = e.x;
    e.rawY = e.y;
    return e;
  }

  /**
   * Mirrors {@code android.view.MotionEvent#obtain(MotionEvent)}: a copy of {@code other}. The
   * event a listener receives is reused for the next one, as Android recycles its events, so code
   * that keeps an event past the callback keeps a copy.
   */
  public static MotionEvent obtain(MotionEvent other) {
    MotionEvent e = new MotionEvent(other.action, other.x, other.y, other.eventTime);
    e.rawX = other.rawX;
    e.rawY = other.rawY;
    return e;
  }

  public int getAction() {
    return action;
  }

  /**
   * X relative to the receiving view's left edge. A float, as on Android; the panel reports whole
   * pixels.
   */
  public final float getX() {
    return x;
  }

  /** Y relative to the receiving view's top edge. */
  public final float getY() {
    return y;
  }

  /** Screen-absolute X. */
  public final float getRawX() {
    return rawX;
  }

  /** Screen-absolute Y. */
  public final float getRawY() {
    return rawY;
  }

  public long getEventTime() {
    return eventTime;
  }
}
