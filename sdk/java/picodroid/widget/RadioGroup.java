// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.annotation.Hide;
import picodroid.content.Context;
import picodroid.view.View;

/**
 * Mirrors {@code android.widget.RadioGroup}: a vertical {@link LinearLayout} that enforces
 * single-selection across the {@link RadioButton}s added to it.
 *
 * <p>As on Android, the group wires its own internal checked-change listener onto each RadioButton
 * it tracks, in a slot of its own, so an app's {@code setOnCheckedChangeListener} on a member
 * button coexists with it. Buttons added without an explicit id get one auto-assigned so {@link
 * #getCheckedRadioButtonId()} stays meaningful.
 */
public class RadioGroup extends LinearLayout {
  /** Auto-id pool for buttons added without {@code setId} — high range to dodge app ids. */
  private static int nextAutoId = 0x01000000;

  private RadioButton[] buttons = new RadioButton[4];
  private int buttonCount;
  private int checkedId = View.NO_ID;

  /** {@link #select} is changing the buttons: their own changes are not selections. */
  private boolean mSelecting;

  private OnCheckedChangeListener onCheckedChangeListener;

  public RadioGroup(Context ctx) {
    super(ctx);
  }

  /** For the inflater's native path, which makes the widget itself ({@link InflaterSupport}). */
  @Hide("the (Context) constructor")
  protected RadioGroup(int nativeHandle) {
    super(nativeHandle);
  }

  /**
   * Every {@code addView} overload funnels through here, so a button added with layout params (what
   * the inflater and LinearLayout callers do) is tracked like one added bare.
   */
  @Override
  public void onViewAdded(View child) {
    if (child instanceof RadioButton) {
      track((RadioButton) child);
    }
  }

  private void track(RadioButton button) {
    if (button.getId() == View.NO_ID) {
      button.setId(nextAutoId++);
    }
    if (buttonCount == buttons.length) {
      RadioButton[] bigger = new RadioButton[buttons.length * 2];
      System.arraycopy(buttons, 0, bigger, 0, buttonCount);
      buttons = bigger;
    }
    buttons[buttonCount++] = button;
    // Android's CheckedStateTracker: a newly checked button unchecks the previous selection and
    // becomes the checked id; an unchecked one leaves the id where it was.
    button.setOnCheckedChangeWidgetListener(
        (buttonView, isChecked) -> {
          if (isChecked && !mSelecting) {
            select(buttonView.getId());
          }
        });
    if (button.isChecked()) {
      setCheckedId(button.getId());
    }
  }

  private RadioButton findButton(int id) {
    for (int i = 0; i < buttonCount; i++) {
      if (buttons[i].getId() == id) {
        return buttons[i];
      }
    }
    return null;
  }

  private void setCheckedId(int id) {
    checkedId = id;
    if (onCheckedChangeListener != null) {
      onCheckedChangeListener.onCheckedChanged(this, id);
    }
  }

  /**
   * Mirrors {@code RadioGroup#check(int)}: select {@code id}, unchecking the previous button.
   * {@link View#NO_ID} clears the selection, as {@link #clearCheck()} does.
   */
  public void check(int id) {
    if (id == View.NO_ID) {
      clearCheck();
      return;
    }
    if (id == checkedId) {
      return;
    }
    if (findButton(id) != null) {
      select(id);
    }
  }

  /** Makes {@code id} the one checked button and reports it once. */
  private void select(int id) {
    mSelecting = true;
    RadioButton prev = findButton(checkedId);
    if (prev != null && checkedId != id) {
      prev.setChecked(false);
    }
    RadioButton next = findButton(id);
    if (next != null) {
      next.setChecked(true);
    }
    mSelecting = false;
    setCheckedId(id);
  }

  /** Mirrors {@code RadioGroup#clearCheck()}: uncheck everything, listener fires with NO_ID. */
  public void clearCheck() {
    select(View.NO_ID);
  }

  /** Mirrors {@code RadioGroup#getCheckedRadioButtonId()}; {@link View#NO_ID} when none. */
  public int getCheckedRadioButtonId() {
    return checkedId;
  }

  public void setOnCheckedChangeListener(OnCheckedChangeListener listener) {
    this.onCheckedChangeListener = listener;
  }

  /** Mirrors {@code android.widget.RadioGroup.OnCheckedChangeListener}. */
  public interface OnCheckedChangeListener {
    void onCheckedChanged(RadioGroup group, int checkedId);
  }
}
