// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;
import picodroid.text.TextUtils;

public class ToggleButton extends CompoundButton {
  public ToggleButton(Context ctx) {
    super(ctx, nativeCreate());
  }

  private static native int nativeCreate();

  public void setTextOn(CharSequence text) {
    nativeSetTextOn(TextUtils.plain(text));
  }

  public void setTextOff(CharSequence text) {
    nativeSetTextOff(TextUtils.plain(text));
  }

  private native void nativeSetTextOn(String text);

  private native void nativeSetTextOff(String text);
}
