// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;

/**
 * Mirrors {@code android.widget.SeekBar}: a {@link ProgressBar} with a thumb. The range, {@code
 * incrementProgressBy} and the progress tints are {@code ProgressBar}'s. A programmatic change of
 * the progress reaches the listener with {@code fromUser == false}, as on Android; setting the
 * progress the bar already has reports nothing.
 */
public class SeekBar extends AbsSeekBar {
  private OnSeekBarChangeListener onSeekBarChangeListener;

  public SeekBar(Context ctx) {
    super(ctx, nativeCreate());
  }

  private static native int nativeCreate();

  /** The slider's own value: a drag moves it without passing through here. */
  @Override
  public native int getProgress();

  /** As on Android, a progress outside the new range is pulled into it. */
  @Override
  public void setMax(int max) {
    int before = sync();
    super.setMax(max);
    changedFrom(before);
  }

  @Override
  public void setMin(int min) {
    int before = sync();
    super.setMin(min);
    changedFrom(before);
  }

  @Override
  public void setProgress(int progress) {
    setProgress(progress, false);
  }

  @Override
  public void setProgress(int progress, boolean animate) {
    int before = sync();
    super.setProgress(progress, animate);
    changedFrom(before);
  }

  /** Brings {@link ProgressBar}'s copy up to date with a drag before it is worked from. */
  private int sync() {
    progress = getProgress();
    return progress;
  }

  private void changedFrom(int before) {
    if (progress != before) {
      notifyProgressChanged(false);
    }
  }

  /**
   * Synthetically advance the slider and fire a progress-change event for headless testing.
   * Registered listener runs on the next main-loop dispatch tick.
   */
  public native void performProgressChange();

  /**
   * Synthetically fire a press/release pair for headless testing — drives
   * onStartTrackingTouch/onStopTrackingTouch through the real LVGL event path.
   */
  public native void performTrackingTouch();

  public void setOnSeekBarChangeListener(OnSeekBarChangeListener listener) {
    this.onSeekBarChangeListener = listener;
    nativeRegisterChangeListener();
  }

  private native void nativeRegisterChangeListener();

  /** The framework's drag or key change: {@code fromUser == true}. */
  void fireProgressChanged() {
    notifyProgressChanged(true);
  }

  private void notifyProgressChanged(boolean fromUser) {
    if (onSeekBarChangeListener != null) {
      onSeekBarChangeListener.onProgressChanged(this, getProgress(), fromUser);
    }
  }

  /** Fans the LVGL press/release edge out to the tracking callbacks. */
  void fireTrackingTouch(boolean start) {
    if (onSeekBarChangeListener != null) {
      if (start) {
        onSeekBarChangeListener.onStartTrackingTouch(this);
      } else {
        onSeekBarChangeListener.onStopTrackingTouch(this);
      }
    }
  }

  /**
   * Mirrors {@code android.widget.SeekBar.OnSeekBarChangeListener}: {@link #onProgressChanged}
   * fires on value changes, {@link #onStartTrackingTouch}/{@link #onStopTrackingTouch} on the LVGL
   * press/release edges.
   */
  public interface OnSeekBarChangeListener {
    void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser);

    void onStartTrackingTouch(SeekBar seekBar);

    void onStopTrackingTouch(SeekBar seekBar);
  }
}
