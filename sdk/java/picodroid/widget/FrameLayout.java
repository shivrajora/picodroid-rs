// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.annotation.Hide;
import picodroid.content.Context;
import picodroid.view.ViewGroup;

public class FrameLayout extends ViewGroup {

  public FrameLayout(Context ctx) {
    super(ctx, nativeCreate());
  }

  /** For the inflater's native path, which makes the widget itself ({@link InflaterSupport}). */
  @Hide("the (Context) constructor")
  protected FrameLayout(int nativeHandle) {
    super(nativeHandle);
  }

  private static native int nativeCreate();

  /**
   * Mirrors {@code android.widget.FrameLayout#generateDefaultLayoutParams}: a child added without
   * params fills the frame on both axes.
   */
  @Override
  protected ViewGroup.LayoutParams generateDefaultLayoutParams() {
    return new LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
  }

  /**
   * Mirrors {@code android.widget.FrameLayout.LayoutParams}: {@code gravity} names the edge or
   * centre the child is placed against on each axis ({@code TOP | LEFT} when it names none), and
   * the margins move it in from there, so {@code leftMargin} and {@code topMargin} alone are the
   * child's position. A child added without params is positioned with {@link
   * picodroid.view.View#setPosition setPosition}.
   */
  public static class LayoutParams extends ViewGroup.MarginLayoutParams {
    public int gravity;

    public LayoutParams(int width, int height) {
      super(width, height);
    }

    public LayoutParams(int width, int height, int gravity) {
      super(width, height);
      this.gravity = gravity;
    }
  }
}
