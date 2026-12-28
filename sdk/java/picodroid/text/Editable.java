// SPDX-License-Identifier: GPL-3.0-only
package picodroid.text;

/**
 * Mirrors {@code android.text.Editable}: text that can be changed in place, what {@link
 * picodroid.widget.EditText#getText()} returns. It is the field's own text, not a copy: a change
 * made through it shows in the field, and it reads as whatever the field holds now. No spans or
 * input filters.
 */
public interface Editable extends CharSequence {
  /** Replaces the characters {@code [st, en)} with {@code text}. */
  Editable replace(int st, int en, CharSequence text);

  Editable insert(int where, CharSequence text);

  Editable delete(int st, int en);

  Editable append(CharSequence text);

  Editable append(char text);

  void clear();
}
