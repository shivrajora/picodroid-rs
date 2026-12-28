// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;
import picodroid.text.TextUtils;

public class CheckBox extends CompoundButton {
  public CheckBox(Context ctx) {
    super(ctx, nativeCreate());
  }

  private static native int nativeCreate();

  public void setText(CharSequence text) {
    nativeSetText(TextUtils.plain(text));
  }

  private native void nativeSetText(String text);
}
