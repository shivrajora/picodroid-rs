// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;
import picodroid.text.TextUtils;

/**
 * Mirrors {@code android.widget.RadioButton}: a two-state button with a circular indicator. Mutual
 * exclusion is provided by placing RadioButtons inside a {@link RadioGroup}. As on Android, the
 * user can check one but not uncheck it.
 */
public class RadioButton extends CompoundButton {
  public RadioButton(Context ctx) {
    super(ctx, nativeCreate());
  }

  private static native int nativeCreate();

  public void setText(CharSequence text) {
    nativeSetText(TextUtils.plain(text));
  }

  private native void nativeSetText(String text);

  /** Mirrors Android: a checked radio button stays checked; its group unchecks it. */
  @Override
  public void toggle() {
    if (!isChecked()) {
      super.toggle();
    }
  }

  @Override
  boolean staysChecked() {
    return true;
  }
}
