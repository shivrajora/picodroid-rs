// SPDX-License-Identifier: GPL-3.0-only
package qa_ui;

import picodroid.content.Intent;
import picodroid.content.res.ColorStateList;
import picodroid.graphics.drawable.GradientDrawable;
import picodroid.text.Editable;
import picodroid.text.TextWatcher;
import picodroid.util.Log;
import picodroid.view.MotionEvent;
import picodroid.view.View;
import picodroid.widget.AbsSeekBar;
import picodroid.widget.CheckBox;
import picodroid.widget.EditText;
import picodroid.widget.ImageView;
import picodroid.widget.LinearLayout;
import picodroid.widget.ProgressBar;
import picodroid.widget.RadioButton;
import picodroid.widget.RadioGroup;
import picodroid.widget.SeekBar;

/** The shapes frozen for 1.0: types and behaviour a ported app relies on without naming them. */
final class TypeChecks {
  private final QaUiActivity activity;
  private EditText watched;
  private final StringBuilder heard = new StringBuilder();
  private EditText clearing;
  private final int[] clears = new int[1];

  TypeChecks(QaUiActivity activity) {
    this.activity = activity;
  }

  void run(LinearLayout root) {
    editable(root);
    checkable(root);
    seekBar(root);
    enums();

    Intent launch = activity.getIntent();
    QaUiActivity.check(
        "the entry Activity has its launch Intent",
        launch != null
            && Intent.ACTION_MAIN.equals(launch.getAction())
            && launch.getComponent().getClassName().endsWith("QaUiActivity")
            && activity.getIntent() == launch);
    QaUiActivity.check(
        "stopService of a Service that is not running",
        !activity.stopService(new Intent(activity, QaUiActivity.class)));
    QaUiActivity.check("Log.i returns what it wrote", Log.i("QaUi", "four") >= 4);
    View plain = new View(activity);
    root.addView(plain);
    boolean silent = plain.performClick();
    plain.setOnClickListener(v -> {});
    QaUiActivity.check("performClick says whether it was heard", !silent && plain.performClick());
    root.removeView(plain);
    MotionEvent e = MotionEvent.obtain(0, 0, MotionEvent.ACTION_CANCEL, 7f, 9f, 0);
    float x = e.getX();
    float y = e.getRawY();
    QaUiActivity.check(
        "ACTION_CANCEL and float coordinates", e.getAction() == 3 && x == 7f && y == 9f);
  }

  private void editable(LinearLayout root) {
    EditText et = new EditText(activity);
    root.addView(et);
    et.setHint("hint");
    QaUiActivity.check("edit default empty", et.getText().length() == 0);
    StringBuilder source = new StringBuilder("abc");
    et.setText(source); // a CharSequence that is no String
    QaUiActivity.check("edit setText/getText", et.getText().toString().equals("abc"));
    Editable text = et.getText();
    text.append("de").append('f').insert(0, "_").delete(1, 3).replace(0, 1, "<");
    QaUiActivity.check("Editable edits the field", "<cdef".equals(et.getText().toString()));
    QaUiActivity.check(
        "Editable is a live CharSequence",
        text.length() == 5
            && text.charAt(1) == 'c'
            && "cd".equals(text.subSequence(1, 3).toString())
            && ("" + text).equals("<cdef"));
    text.clear();
    QaUiActivity.check("Editable.clear", et.getText().toString().isEmpty());
    StringBuilder sb = new StringBuilder();
    for (int i = 0; i < 300; i++) {
      sb.append((char) ('A' + i % 26));
    }
    String longText = sb.toString();
    et.setText(longText);
    QaUiActivity.check("edit 300-char round trip", et.getText().toString().equals(longText));
    root.removeView(et);

    // The watchers hear of these on the main loop's next turn: deferred() checks.
    watched = new EditText(activity);
    root.addView(watched);
    watched.setText("hello world");
    watched.addTextChangedListener(new Recorder(heard));
    watched.setText("hello brave world");
    TextWatcher removed = new Recorder(null);
    watched.addTextChangedListener(removed);
    watched.removeTextChangedListener(removed);
    clearing = new EditText(activity);
    root.addView(clearing);
    clearing.addTextChangedListener(
        new TextWatcher() {
          @Override
          public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

          @Override
          public void onTextChanged(CharSequence s, int start, int before, int count) {}

          @Override
          public void afterTextChanged(Editable s) {
            if (s.length() > 0) {
              clears[0]++;
              s.clear();
            }
          }
        });
    clearing.setText("gone");
  }

  /** Spells what it hears: {@code before start,count,after|on start,before,count|after}. */
  private static final class Recorder implements TextWatcher {
    private final StringBuilder out;

    Recorder(StringBuilder out) {
      this.out = out;
    }

    @Override
    public void beforeTextChanged(CharSequence s, int start, int count, int after) {
      out.append(s).append(' ').append(start).append(count).append(after).append('|');
    }

    @Override
    public void onTextChanged(CharSequence s, int start, int before, int count) {
      out.append(s).append(' ').append(start).append(before).append(count).append('|');
    }

    @Override
    public void afterTextChanged(Editable s) {
      out.append(s);
    }
  }

  void deferred(LinearLayout root) {
    QaUiActivity.check(
        "TextWatcher reports the change: " + heard,
        heard.toString().equals("hello world 606|hello brave world 606|hello brave world"));
    QaUiActivity.check(
        "a watcher may clear the field", clears[0] == 1 && clearing.getText().toString().isEmpty());
    root.removeView(watched);
    root.removeView(clearing);
  }

  private void checkable(LinearLayout root) {
    CheckBox box = new CheckBox(activity);
    root.addView(box);
    StringBuilder log = new StringBuilder();
    box.setOnCheckedChangeListener(
        (b, checked) -> {
          log.append(checked ? '+' : '-');
          b.setChecked(true); // inside the callback: changes the box, calls nobody
        });
    box.setChecked(false); // no change, no call
    box.setChecked(true);
    box.setChecked(false); // the listener checks it again
    box.toggle();
    QaUiActivity.check(
        "setChecked calls the listener on a change: " + log,
        log.toString().equals("+--") && box.isChecked());
    root.removeView(box);

    RadioGroup group = new RadioGroup(activity);
    RadioButton a = new RadioButton(activity);
    RadioButton b = new RadioButton(activity);
    group.addView(a);
    group.addView(b);
    root.addView(group);
    StringBuilder seen = new StringBuilder();
    a.setOnCheckedChangeListener((v, checked) -> seen.append(checked ? "A" : "a"));
    b.setOnCheckedChangeListener((v, checked) -> seen.append(checked ? "B" : "b"));
    int[] selections = new int[1];
    group.setOnCheckedChangeListener((g, id) -> selections[0]++);
    a.setChecked(true);
    b.setChecked(true);
    b.toggle(); // a checked radio button stays checked
    QaUiActivity.check(
        "a group's buttons report both sides of a change: " + seen,
        seen.toString().equals("AaB") && selections[0] == 2 && b.isChecked() && !a.isChecked());
    root.removeView(group);
  }

  private void seekBar(LinearLayout root) {
    SeekBar seek = new SeekBar(activity);
    root.addView(seek);
    ProgressBar bar = seek;
    bar.setMin(10);
    bar.setMax(50);
    bar.setProgress(20);
    bar.incrementProgressBy(5);
    QaUiActivity.check(
        "SeekBar is a ProgressBar",
        seek instanceof AbsSeekBar
            && seek.getProgress() == 25
            && seek.getMin() == 10
            && seek.getMax() == 50
            && !seek.isIndeterminate());
    bar.setProgress(5);
    ColorStateList tint = ColorStateList.valueOf(0xFF00FF00);
    bar.setProgressTintList(tint);
    QaUiActivity.check(
        "SeekBar clamps to min and takes a tint",
        seek.getProgress() == 10 && seek.getProgressTintList() == tint);
    root.removeView(seek);
  }

  private static void enums() {
    ImageView.ScaleType type = ImageView.ScaleType.valueOf("CENTER_CROP");
    String via;
    switch (type) {
      case CENTER_CROP:
        via = "crop";
        break;
      default:
        via = "other";
        break;
    }
    QaUiActivity.check(
        "ScaleType is an enum",
        "crop".equals(via)
            && ImageView.ScaleType.values().length == 8
            && ImageView.ScaleType.FIT_XY.ordinal() == 1);
    QaUiActivity.check(
        "Orientation is an enum",
        GradientDrawable.Orientation.values().length == 4
            && "LEFT_RIGHT".equals(GradientDrawable.Orientation.LEFT_RIGHT.name()));
  }
}
