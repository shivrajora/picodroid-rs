// SPDX-License-Identifier: GPL-3.0-only
package picodroid.widget;

import picodroid.text.Editable;
import picodroid.text.TextUtils;

/** {@link EditText#getText()}: the field seen as an {@link Editable}. Holds no text of its own. */
final class FieldText implements Editable {
  private final EditText field;

  FieldText(EditText field) {
    this.field = field;
  }

  @Override
  public String toString() {
    return field.nativeGetText();
  }

  @Override
  public int length() {
    return toString().length();
  }

  @Override
  public char charAt(int index) {
    return toString().charAt(index);
  }

  @Override
  public CharSequence subSequence(int start, int end) {
    return toString().substring(start, end);
  }

  @Override
  public Editable replace(int st, int en, CharSequence text) {
    String s = toString();
    field.setText(s.substring(0, st) + TextUtils.plain(text) + s.substring(en));
    return this;
  }

  @Override
  public Editable insert(int where, CharSequence text) {
    return replace(where, where, text);
  }

  @Override
  public Editable delete(int st, int en) {
    return replace(st, en, "");
  }

  @Override
  public Editable append(CharSequence text) {
    field.setText(toString() + TextUtils.plain(text));
    return this;
  }

  @Override
  public Editable append(char text) {
    return append(String.valueOf(text));
  }

  @Override
  public void clear() {
    field.setText("");
  }
}
