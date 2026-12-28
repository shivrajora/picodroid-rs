// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.content.Context;
import picodroid.text.Editable;
import picodroid.text.TextUtils;
import picodroid.text.TextWatcher;

/**
 * Single-line text input. Tapping pops up the system soft keyboard by default; opt-out via {@link
 * #setShowKeyboardOnTouch}{@code (false)} when constructing an explicit {@link Keyboard} instance.
 *
 * <p>Done-detection: register an {@link OnEditorActionListener} via {@link
 * #setOnEditorActionListener} to react to the keyboard's OK / Enter key. The listener fires only
 * for the implicit system keyboard; explicit {@code Keyboard} instances use {@link
 * Keyboard#setOnReadyListener} instead.
 *
 * <p>A {@link TextView}, as on Android: {@code setTextSize}, {@code setTextColor}, {@code
 * setGravity} and {@code setSingleLine} reach the field (its text area, which draws the text and
 * the cursor in the face and colour set); {@code setEllipsize} and {@code setMaxLines} are label
 * concerns and do nothing on a field.
 */
public class EditText extends TextView {

  private TextView.OnEditorActionListener editorActionListener;
  private TextWatcher[] watchers;
  private int watcherCount;

  /** {@link #getText()}'s view of this field, made on first use. */
  private Editable editable;

  public EditText(Context ctx) {
    super(ctx, nativeCreate());
    // Focusable by default, as on Android: `requestFocus()` works without a
    // `setFocusable(true)` first, and on a keypad board the field takes the
    // focus ring's select (ENTER opens the keyboard).
    setFocusable(true);
  }

  private static native int nativeCreate();

  /**
   * Mirrors Android: the field's text. Its own native, not {@link TextView#setText}'s: the textarea
   * keeps the cursor and the typed text, and a programmatic set after typing must land even when it
   * equals what the label layer last saw.
   */
  @Override
  public void setText(CharSequence text) {
    nativeSetText(TextUtils.plain(text));
  }

  private native void nativeSetText(String text);

  /** Mirrors Android's {@code getText()}: the field's text, live and changeable. */
  @Override
  public Editable getText() {
    if (editable == null) {
      editable = new FieldText(this);
    }
    return editable;
  }

  native String nativeGetText();

  public void setHint(CharSequence hint) {
    nativeSetHint(TextUtils.plain(hint));
  }

  private native void nativeSetHint(String hint);

  /**
   * Toggle whether tapping this EditText pops up the system soft keyboard. Default {@code true}.
   * Apps that construct their own {@link Keyboard} instance for full control over placement should
   * call {@code setShowKeyboardOnTouch(false)} so the system one doesn't also appear.
   */
  public native void setShowKeyboardOnTouch(boolean enabled);

  /**
   * Set the input type, mirroring {@code android.widget.TextView.setInputType}. The class picks the
   * keyboard: {@link picodroid.text.InputType#TYPE_CLASS_NUMBER} makes the system keyboard open in
   * digit-pad mode for this field; anything else uses the default text layout. A password variation
   * ({@link picodroid.text.InputType#TYPE_TEXT_VARIATION_PASSWORD}) masks the field with bullets,
   * briefly showing each character as it is typed; {@link #getText} still reads the real text.
   */
  public native void setInputType(int type);

  /**
   * Register a listener for the system keyboard's OK / Enter key. Pass {@code null} to clear; in
   * that case the keyboard falls back to its default auto-dismiss behavior.
   */
  public void setOnEditorActionListener(TextView.OnEditorActionListener listener) {
    this.editorActionListener = listener;
    nativeRegisterEditorActionListener();
  }

  /**
   * Invoked from native code when the system keyboard's OK key fires while bound to this EditText.
   * Returns {@code true} if the listener consumed the action — in which case the native layer skips
   * its default dismiss.
   */
  boolean fireEditorAction(int actionId) {
    if (editorActionListener == null) {
      return false;
    }
    return editorActionListener.onEditorAction(this, actionId, null);
  }

  private native void nativeRegisterEditorActionListener();

  /**
   * Mirrors {@code android.widget.TextView#addTextChangedListener}. As on Android, {@link #setText}
   * also triggers the watcher; see {@link TextWatcher} for when the callbacks run.
   */
  public void addTextChangedListener(TextWatcher watcher) {
    if (watcher == null) {
      return;
    }
    if (watcherCount == 0) {
      mText = nativeGetText(); // what the first change is measured against
    }
    if (watchers == null) {
      watchers = new TextWatcher[2];
    }
    if (watcherCount == watchers.length) {
      TextWatcher[] bigger = new TextWatcher[watchers.length * 2];
      System.arraycopy(watchers, 0, bigger, 0, watcherCount);
      watchers = bigger;
    }
    watchers[watcherCount++] = watcher;
    nativeRegisterTextChangedListener();
  }

  /** Mirrors {@code android.widget.TextView#removeTextChangedListener}. */
  public void removeTextChangedListener(TextWatcher watcher) {
    for (int i = 0; i < watcherCount; i++) {
      if (watchers[i] == watcher) {
        for (int j = i; j < watcherCount - 1; j++) {
          watchers[j] = watchers[j + 1];
        }
        watchers[--watcherCount] = null;
        return;
      }
    }
  }

  /**
   * Invoked from native code when the textarea content changed. Re-reads the current text once and
   * fans it out — the native queue carries only the widget handle, so a burst of keystrokes
   * coalesces into one callback with the final text. What changed is worked out against the text
   * last reported.
   */
  void fireTextChanged() {
    if (watcherCount == 0) {
      return;
    }
    String before = mText;
    String now = nativeGetText();
    mText = now;
    int shorter = Math.min(before.length(), now.length());
    int start = 0;
    while (start < shorter && before.charAt(start) == now.charAt(start)) {
      start++;
    }
    int same = 0; // the unchanged tail
    while (same < shorter - start
        && before.charAt(before.length() - 1 - same) == now.charAt(now.length() - 1 - same)) {
      same++;
    }
    int removed = before.length() - same - start;
    int added = now.length() - same - start;
    if (removed == 0 && added == 0) {
      return; // changed and changed back within the turn
    }
    Editable text = getText();
    for (int i = 0; i < watcherCount; i++) {
      TextWatcher w = watchers[i];
      w.beforeTextChanged(before, start, removed, added);
      w.onTextChanged(now, start, removed, added);
      w.afterTextChanged(text);
    }
  }

  private native void nativeRegisterTextChangedListener();
}
