// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.annotation.Hide;
import picodroid.content.Context;
import picodroid.view.View;

/**
 * Shared superclass for two-state widgets ({@link CheckBox}, {@link Switch}, {@link ToggleButton})
 * that mirror Android's {@code android.widget.CompoundButton}. Holds the typed checked-change
 * listener and the package-private {@code fireCheckedChanged} dispatch hook called from the native
 * event loop.
 */
public abstract class CompoundButton extends View {
  OnCheckedChangeListener onCheckedChangeListener;

  /**
   * The framework's own listener (a {@link RadioGroup} tracking its buttons), kept apart from the
   * app's so neither displaces the other; mirrors Android's {@code
   * setOnCheckedChangeWidgetListener}.
   */
  OnCheckedChangeListener mWidgetListener;

  /** A listener is running, as Android's field of the same name. */
  private boolean mBroadcasting;

  @Hide("the (Context) constructor")
  protected CompoundButton(int nativeHandle) {
    this(null, nativeHandle);
  }

  @Hide("the (Context) constructor")
  protected CompoundButton(Context ctx, int nativeHandle) {
    super(ctx, nativeHandle);
    // Focusable by default, as on Android (see Button).
    setFocusable(true);
  }

  /** Returns whether this widget is currently in the checked state. */
  public native boolean isChecked();

  /**
   * Mirrors Android: sets the checked state and, when that changes it, calls the listener before
   * returning. A change the listener makes to this same button does not call it again.
   */
  public void setChecked(boolean checked) {
    if (isChecked() != checked) {
      nativeSetChecked(checked);
      notifyChanged();
    }
  }

  /** Mirrors Android: {@code setChecked(!isChecked())}. */
  public void toggle() {
    setChecked(!isChecked());
  }

  /** The widget state alone. */
  native void nativeSetChecked(boolean checked);

  /**
   * Register a listener invoked whenever the checked state changes, by the user or {@link
   * #setChecked}. Pass {@code null} to clear.
   */
  public void setOnCheckedChangeListener(OnCheckedChangeListener listener) {
    this.onCheckedChangeListener = listener;
    nativeRegisterCheckedChangeListener();
  }

  /**
   * Synthesize a checked-change event for headless testing. Toggles the underlying state and fires
   * the registered listener on the next main-loop dispatch tick.
   */
  public native void performCheckedChange();

  native void nativeRegisterCheckedChangeListener();

  void setOnCheckedChangeWidgetListener(OnCheckedChangeListener listener) {
    this.mWidgetListener = listener;
    nativeRegisterCheckedChangeListener();
  }

  /**
   * Whether a tap leaves this button checked when it already is: a {@link RadioButton}. LVGL's
   * widget has toggled by the time the framework hears of the tap.
   */
  boolean staysChecked() {
    return false;
  }

  /** The framework's call after a tap changed the widget. */
  void fireCheckedChanged() {
    if (staysChecked() && !isChecked()) {
      nativeSetChecked(true);
      return;
    }
    notifyChanged();
  }

  private void notifyChanged() {
    if (mBroadcasting) {
      return;
    }
    mBroadcasting = true;
    boolean checked = isChecked();
    if (mWidgetListener != null) {
      mWidgetListener.onCheckedChanged(this, checked);
    }
    if (onCheckedChangeListener != null) {
      onCheckedChangeListener.onCheckedChanged(this, checked);
    }
    mBroadcasting = false;
  }

  /** Mirrors {@code android.widget.CompoundButton.OnCheckedChangeListener}. */
  public interface OnCheckedChangeListener {
    void onCheckedChanged(CompoundButton buttonView, boolean isChecked);
  }
}
