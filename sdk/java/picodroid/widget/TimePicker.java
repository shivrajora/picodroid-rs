// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;
import picodroid.view.View;

/**
 * Inline time picker. Backed by three side-by-side LVGL {@code lv_roller}s — hour, minute, and an
 * AM/PM column that's hidden in 24-hour mode (the default). Either roller settling on a new value
 * fires {@link #setOnTimeChangedListener}.
 *
 * <p>The internal {@link #getHour()} / {@link #setTime(int, int)} contract always uses 0..23 hour
 * values, regardless of display mode — matches Android's {@code TimePicker} API 23+.
 */
public class TimePicker extends View {
  private OnTimeChangedListener timeChangedListener;

  public TimePicker(Context ctx) {
    super(ctx, nativeCreate());
  }

  /** Mirrors Android: the hour, 0..23 whatever the display mode. */
  public void setHour(int hour) {
    setTime(hour, getMinute());
  }

  /** Mirrors Android: the minute, 0..59. */
  public void setMinute(int minute) {
    setTime(getHour(), minute);
  }

  /** Both fields at once, for the two setters above. */
  private native void setTime(int hour, int minute);

  /** Returns the underlying hour 0..23, regardless of display mode. */
  public native int getHour();

  public native int getMinute();

  /**
   * Toggle between 24-hour ({@code true}, the default) and 12-hour ({@code false}) display.
   * Preserves the underlying time across the switch — e.g. switching at 13:30 lands on 1:30 PM.
   */
  public void setIs24HourView(Boolean is24HourView) {
    nativeSetIs24HourView(is24HourView);
  }

  private native void nativeSetIs24HourView(boolean is24Hour);

  public native boolean is24HourView();

  public void setOnTimeChangedListener(OnTimeChangedListener listener) {
    this.timeChangedListener = listener;
    nativeRegisterTimeChangedListener();
  }

  void fireTimeChanged() {
    if (timeChangedListener != null) {
      timeChangedListener.onTimeChanged(this, getHour(), getMinute());
    }
  }

  private static native int nativeCreate();

  private native void nativeRegisterTimeChangedListener();

  /** Mirrors {@code android.widget.TimePicker.OnTimeChangedListener}. */
  public interface OnTimeChangedListener {
    void onTimeChanged(TimePicker view, int hourOfDay, int minute);
  }
}
