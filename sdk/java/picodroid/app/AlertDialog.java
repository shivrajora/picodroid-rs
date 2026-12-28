// SPDX-License-Identifier: GPL-3.0-only
package picodroid.app;

import picodroid.content.Context;
import picodroid.content.DialogInterface;
import picodroid.text.TextUtils;

/**
 * A modal dialog with a title, a message or a list, and up to three buttons, built with {@link
 * Builder} as on Android. A shown dialog is held by the framework until it goes away — what
 * Android's window manager does for a dialog's window — so {@code new
 * AlertDialog.Builder(this)....show()} is a complete statement and the app keeps a reference only
 * when it wants to dismiss the dialog itself. Unlike Android, picodroid frees a dialog's widgets on
 * dismiss, so a dismissed dialog cannot be shown again.
 */
public class AlertDialog implements DialogInterface {
  // Match Android values verbatim so apps porting in idioms like
  // `which == DialogInterface.BUTTON_POSITIVE` keep working.
  static final int WHICH_POSITIVE_INTERNAL = 0;
  static final int WHICH_NEGATIVE_INTERNAL = 1;
  static final int WHICH_NEUTRAL_INTERNAL = 2;

  // List render modes, shared with the native side via nativeCreateWithList.
  static final int LIST_MODE_ITEMS = 0;
  static final int LIST_MODE_SINGLE = 1;
  static final int LIST_MODE_MULTI = 2;

  // Hard cap matching the native renderer constraint (focusable rows beyond
  // ~12 stall the 48 KB LVGL renderer). A button-matrix is one object, but
  // the cap stays as documented defence — the Builder throws past it.
  static final int MAX_LIST_ITEMS = 12;

  // 0 once dismissed. Unlike Android, picodroid frees a dialog's widgets on dismiss (an embedded
  // panel cannot keep dismissed dialogs around for a re-show), so a dismissed dialog cannot be
  // shown again and a second dismiss has nothing to do.
  private int nativeHandle;
  // True from show() until the dialog goes away, however it goes: dismiss(), a button, a pick in
  // a plain item list, or BACK, which the framework answers natively and reports through
  // fireDismiss.
  private boolean showing;
  private DialogInterface.OnDismissListener dismissListener;
  private DialogInterface.OnClickListener positiveListener;
  private DialogInterface.OnClickListener negativeListener;
  private DialogInterface.OnClickListener neutralListener;

  // List state (populated for setItems / setSingleChoiceItems variants).
  private int listMode = LIST_MODE_ITEMS;
  private DialogInterface.OnClickListener itemsListener;
  // Multi-choice state: the caller's boolean[] is mutated in place (Android
  // semantics) and the typed listener fires per toggle.
  private DialogInterface.OnMultiChoiceClickListener multiChoiceListener;
  private boolean[] checkedItems;

  /**
   * The dialogs showing right now, oldest first: what Android's window manager holds for a shown
   * dialog's window. A dialog is held from {@link #show} until it goes away, by {@link #dismiss}, a
   * button, a pick in a plain item list, BACK, or its Activity finishing or being covered, so the
   * app need not keep it anywhere. A static is a GC root; the array grows by doubling (the
   * framework shows a handful at most).
   */
  private static AlertDialog[] sShowing = new AlertDialog[4];

  private static int sShowingCount;

  private AlertDialog(int nativeHandle) {
    this.nativeHandle = nativeHandle;
  }

  /**
   * Shows the dialog and hands it to the framework, which holds it until it is dismissed and
   * delivers its clicks to it. Mirrors {@code Dialog#show}.
   */
  public void show() {
    if (nativeHandle == 0) {
      throw new IllegalStateException(
          "AlertDialog.show: this dialog was dismissed; picodroid frees a dismissed dialog, create"
              + " a new one");
    }
    // Name this object as the receiver of the dialog's clicks and of the dismissals the framework
    // makes itself. Only a shown dialog is bound: one built and never shown is garbage like any
    // other object.
    nativeRegisterButtonClickListener();
    nativeShow(nativeHandle);
    showing = true;
    addShowing(this);
  }

  private static void addShowing(AlertDialog d) {
    for (int i = 0; i < sShowingCount; i++) {
      if (sShowing[i] == d) {
        return;
      }
    }
    if (sShowingCount == sShowing.length) {
      AlertDialog[] bigger = new AlertDialog[sShowing.length * 2];
      System.arraycopy(sShowing, 0, bigger, 0, sShowingCount);
      sShowing = bigger;
    }
    sShowing[sShowingCount++] = d;
  }

  private static void removeShowing(AlertDialog d) {
    for (int i = 0; i < sShowingCount; i++) {
      if (sShowing[i] == d) {
        for (int j = i; j < sShowingCount - 1; j++) {
          sShowing[j] = sShowing[j + 1];
        }
        sShowing[--sShowingCount] = null;
        return;
      }
    }
  }

  /** Mirrors {@code Dialog#isShowing}: true from {@link #show} until the dialog is dismissed. */
  public boolean isShowing() {
    return showing;
  }

  /**
   * Mirrors {@code Dialog#setOnDismissListener}: {@code listener} runs once, when the dialog goes
   * away — after {@link #dismiss}, a button or a pick in a plain item list, and after BACK, which
   * dismisses a showing dialog as Android's cancelable default does.
   */
  public void setOnDismissListener(DialogInterface.OnDismissListener listener) {
    dismissListener = listener;
  }

  /**
   * Dismisses the dialog and frees its widgets. As on Android, dismissing a dialog that is no
   * longer showing (or a second time) has no effect.
   */
  @Override
  public void dismiss() {
    int handle = nativeHandle;
    if (handle == 0) {
      return;
    }
    nativeHandle = 0;
    nativeDismiss(handle);
    dismissed();
  }

  /**
   * Invoked from the native event loop after the framework dismissed the dialog itself: BACK, an
   * Activity finishing or being covered, or a ninth dialog shown at once tears the widgets down
   * natively before Java hears of it, so the handle is dead by now and only the Java side is left
   * to close — and to let go of the dialog.
   */
  void fireDismiss() {
    if (nativeHandle == 0) {
      return;
    }
    nativeHandle = 0;
    dismissed();
  }

  private void dismissed() {
    removeShowing(this);
    showing = false;
    if (dismissListener != null) {
      dismissListener.onDismiss(this);
    }
  }

  @Override
  public void cancel() {
    // Match Android: cancel is just dismiss for a basic AlertDialog.
    dismiss();
  }

  /**
   * Invoked from the native event loop when one of the dialog's buttons is clicked. Runs the
   * matching listener (if any) and then dismisses the dialog, mirroring Android's default behavior.
   * The native layer passes 0 for positive and 1 for negative; we translate to the canonical {@code
   * DialogInterface.BUTTON_POSITIVE} / {@code BUTTON_NEGATIVE} values before invoking the listener.
   */
  void fireButtonClick(int whichInternal) {
    DialogInterface.OnClickListener l;
    int which;
    if (whichInternal == WHICH_POSITIVE_INTERNAL) {
      l = positiveListener;
      which = DialogInterface.BUTTON_POSITIVE;
    } else if (whichInternal == WHICH_NEGATIVE_INTERNAL) {
      l = negativeListener;
      which = DialogInterface.BUTTON_NEGATIVE;
    } else {
      l = neutralListener;
      which = DialogInterface.BUTTON_NEUTRAL;
    }
    if (l != null) {
      l.onClick(this, which);
    }
    dismiss();
  }

  /**
   * Invoked from the native event loop when a list row is clicked. {@code position} is the row
   * index; {@code checked} is its post-click state (always {@code true} for plain item lists).
   * Plain item lists dismiss after the callback (Android); choice lists stay open.
   */
  void fireItemClick(int position, boolean checked) {
    if (listMode == LIST_MODE_ITEMS) {
      if (itemsListener != null) {
        itemsListener.onClick(this, position);
      }
      dismiss();
    } else if (listMode == LIST_MODE_SINGLE) {
      // Single-choice: which == the selected position, dialog stays open.
      if (itemsListener != null) {
        itemsListener.onClick(this, position);
      }
    } else { // LIST_MODE_MULTI
      // Mirror the new checked state into the caller's array (Android mutates
      // the passed boolean[]) and fire the typed listener; dialog stays open.
      if (checkedItems != null && position >= 0 && position < checkedItems.length) {
        checkedItems[position] = checked;
      }
      if (multiChoiceListener != null) {
        multiChoiceListener.onClick(this, position, checked);
      }
    }
  }

  private static native int nativeCreate(
      String title, String message, String positiveText, String negativeText, String neutralText);

  // `checkedMask`: bit i is row i — the rows initially checked for the choice modes, the rows
  // disabled for LIST_MODE_ITEMS.
  private static native int nativeCreateWithList(
      String title,
      String message,
      String positiveText,
      String negativeText,
      String neutralText,
      String itemsJoined,
      int mode,
      int checkedMask);

  private static native void nativeShow(int nativeHandle);

  /**
   * Synthetically click list row {@code position} for headless testing — drives {@link
   * #fireItemClick} through the real dispatch queue (and the choice-mode checkable toggle).
   */
  public void performItemClick(int position) {
    if (nativeHandle == 0) {
      return;
    }
    nativePerformItemClick(nativeHandle, position);
  }

  private static native void nativePerformItemClick(int nativeHandle, int position);

  private static native void nativeDismiss(int nativeHandle);

  private native void nativeRegisterButtonClickListener();

  /** Joins {@code items} with {@code '\n'}, enforcing the {@link #MAX_LIST_ITEMS} cap. */
  private static String joinItems(CharSequence[] items) {
    if (items.length > MAX_LIST_ITEMS) {
      throw new IllegalArgumentException(
          "AlertDialog list capped at "
              + MAX_LIST_ITEMS
              + " items (LVGL renderer constraint); got "
              + items.length);
    }
    StringBuilder sb = new StringBuilder();
    for (int i = 0; i < items.length; i++) {
      if (i > 0) {
        sb.append('\n');
      }
      sb.append(TextUtils.plain(items[i]));
    }
    return sb.toString();
  }

  public static class Builder {
    private String title = "";
    private String message = "";
    private String positiveText;
    private DialogInterface.OnClickListener positiveListener;
    private String negativeText;
    private DialogInterface.OnClickListener negativeListener;
    private String neutralText;
    private DialogInterface.OnClickListener neutralListener;
    private String itemsJoined;
    private int listMode = LIST_MODE_ITEMS;
    private int checkedMask;
    private int disabledMask;
    private DialogInterface.OnClickListener itemsListener;
    private DialogInterface.OnMultiChoiceClickListener multiChoiceListener;
    private boolean[] checkedItems;
    private DialogInterface.OnDismissListener dismissListener;

    public Builder(Context ctx) {}

    public Builder setTitle(CharSequence title) {
      this.title = TextUtils.plain(title);
      return this;
    }

    public Builder setMessage(CharSequence message) {
      this.message = TextUtils.plain(message);
      return this;
    }

    public Builder setPositiveButton(CharSequence text, DialogInterface.OnClickListener listener) {
      this.positiveText = text == null ? null : text.toString();
      this.positiveListener = listener;
      return this;
    }

    public Builder setNegativeButton(CharSequence text, DialogInterface.OnClickListener listener) {
      this.negativeText = text == null ? null : text.toString();
      this.negativeListener = listener;
      return this;
    }

    /** Mirrors {@code AlertDialog.Builder#setNeutralButton}; placed leftmost, Android-style. */
    public Builder setNeutralButton(CharSequence text, DialogInterface.OnClickListener listener) {
      this.neutralText = text == null ? null : text.toString();
      this.neutralListener = listener;
      return this;
    }

    /**
     * Mirrors {@code AlertDialog.Builder#setItems}: a tappable list, each row dismissing the dialog
     * and reporting its index to {@code listener.onClick(dialog, position)}. Capped at {@link
     * #MAX_LIST_ITEMS} rows (throws {@code IllegalArgumentException} past it). Per Android, a
     * {@code setMessage} also set wins and the list is dropped (logged native-side).
     */
    public Builder setItems(CharSequence[] items, DialogInterface.OnClickListener listener) {
      this.itemsJoined = joinItems(items);
      this.listMode = LIST_MODE_ITEMS;
      this.itemsListener = listener;
      return this;
    }

    /**
     * The rows of a {@link #setItems} list that are disabled, bit {@code i} for row {@code i}:
     * drawn dimmed, skipped by the keys, and inert to a tap, the dialog staying open — how the
     * framework presents a disabled {@code MenuItem} of the options menu. Not an Android API (there
     * the list's adapter decides); for the framework's own use.
     */
    Builder setDisabledItems(int mask) {
      this.disabledMask = mask;
      return this;
    }

    /**
     * Mirrors {@code AlertDialog.Builder#setSingleChoiceItems}: a radio-style list with {@code
     * checkedItem} initially selected ({@code -1} for none). Tapping a row selects it (the dialog
     * stays open) and reports the index to {@code listener.onClick(dialog, position)}.
     */
    public Builder setSingleChoiceItems(
        CharSequence[] items, int checkedItem, DialogInterface.OnClickListener listener) {
      this.itemsJoined = joinItems(items);
      this.listMode = LIST_MODE_SINGLE;
      this.checkedMask = checkedItem >= 0 ? (1 << checkedItem) : 0;
      this.itemsListener = listener;
      return this;
    }

    /**
     * Mirrors {@code AlertDialog.Builder#setMultiChoiceItems}: a checkbox list. {@code
     * checkedItems} seeds the initial state and — as on Android — is mutated in place as rows
     * toggle; {@code listener.onClick(dialog, which, isChecked)} fires per toggle. Pass {@code
     * null} for {@code checkedItems} to start all-unchecked.
     */
    public Builder setMultiChoiceItems(
        CharSequence[] items,
        boolean[] checkedItems,
        DialogInterface.OnMultiChoiceClickListener listener) {
      this.itemsJoined = joinItems(items);
      this.listMode = LIST_MODE_MULTI;
      this.checkedItems = checkedItems;
      this.multiChoiceListener = listener;
      int mask = 0;
      if (checkedItems != null) {
        for (int i = 0; i < checkedItems.length && i < MAX_LIST_ITEMS; i++) {
          if (checkedItems[i]) {
            mask |= (1 << i);
          }
        }
      }
      this.checkedMask = mask;
      return this;
    }

    /**
     * Mirrors {@code AlertDialog.Builder#setOnDismissListener}; see {@link
     * AlertDialog#setOnDismissListener}.
     */
    public Builder setOnDismissListener(DialogInterface.OnDismissListener listener) {
      this.dismissListener = listener;
      return this;
    }

    public AlertDialog create() {
      AlertDialog d;
      if (itemsJoined != null) {
        d =
            new AlertDialog(
                nativeCreateWithList(
                    title,
                    message,
                    positiveText == null ? "" : positiveText,
                    negativeText == null ? "" : negativeText,
                    neutralText == null ? "" : neutralText,
                    itemsJoined,
                    listMode,
                    listMode == LIST_MODE_ITEMS ? disabledMask : checkedMask));
        d.listMode = listMode;
        d.itemsListener = itemsListener;
        d.multiChoiceListener = multiChoiceListener;
        d.checkedItems = checkedItems;
      } else {
        d =
            new AlertDialog(
                nativeCreate(
                    title,
                    message,
                    positiveText == null ? "" : positiveText,
                    negativeText == null ? "" : negativeText,
                    neutralText == null ? "" : neutralText));
      }
      d.positiveListener = positiveListener;
      d.negativeListener = negativeListener;
      d.neutralListener = neutralListener;
      d.dismissListener = dismissListener;
      return d;
    }

    /**
     * Creates and shows the dialog. The framework holds a shown dialog until it is dismissed, so
     * keeping the returned dialog is optional.
     */
    public AlertDialog show() {
      AlertDialog d = create();
      d.show();
      return d;
    }
  }
}
