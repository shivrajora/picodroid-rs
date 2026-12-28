// SPDX-License-Identifier: GPL-3.0-only
package picodroid.animation;

/** Mirrors {@code android.animation.TimeInterpolator}: eases a 0..1 animation fraction. */
public interface TimeInterpolator {
  float getInterpolation(float input);
}
