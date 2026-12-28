// SPDX-License-Identifier: GPL-3.0-only
package picodroid.text;

/**
 * Mirrors {@code android.text.TextWatcher}: hears an {@link picodroid.widget.EditText}'s changes.
 *
 * <p>Divergence: the three callbacks run together, on the main loop's next turn after the change,
 * so {@link #beforeTextChanged} cannot act before it. Keystrokes that arrive within one turn are
 * reported as one change.
 */
public interface TextWatcher {
  /**
   * {@code count} characters of {@code s}, the text before the change, from {@code start} were
   * replaced by {@code after} new ones.
   */
  void beforeTextChanged(CharSequence s, int start, int count, int after);

  /**
   * In {@code s}, the text after the change, the {@code count} characters from {@code start}
   * replaced old text of length {@code before}.
   */
  void onTextChanged(CharSequence s, int start, int before, int count);

  /** {@code s} is the field's text; changing it changes the field (and calls back again). */
  void afterTextChanged(Editable s);
}
