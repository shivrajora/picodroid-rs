// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;

/** Mirrors {@code android.widget.AbsSeekBar}: a {@link ProgressBar} the user can move. */
public abstract class AbsSeekBar extends ProgressBar {
  AbsSeekBar(Context ctx, int nativeHandle) {
    super(ctx, nativeHandle);
    setFocusable(true);
  }
}
