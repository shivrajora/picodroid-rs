# Decisions

Dated rationale for the choices that are not obvious from the code, so they are not
re-litigated by the next session. Newest first; append, do not rewrite. A decision that is
reversed gets a new entry pointing at the old one. The design docs under `designs/` carry the
long form where one exists.

## 2026-12-28: what a 1.0 would freeze (the API and the package format)

- **JDK classes have their JDK names** (reverses F3's "defer"): `java.util.concurrent`, `java.net`,
  `javax.net.ssl`, `java.io`, `org.json`. Apps compile `java.*` against the real JDK, so a member
  here is visible to an app only with the JDK's exact descriptor; the classes were reshaped, not
  just moved. The main and background executors have no JDK name and are
  `picodroid.concurrent.AppExecutors`. `ExecutorService` and its five neighbours are compile-only
  builtins: the SDK implements part of each interface, and embedding ours would claim the whole.
- **Signatures were diffed against Android 14, not reviewed by eye.** What still differs is listed
  in `gaps.md` G1 with the reason. `CompoundButton` stays a `View` rather than a `Button`: the
  LVGL switch and checkbox have no button behind them, and the text setters they need are declared.
- **`@Hide` covers constructors that take a native handle and the hooks a subclass could reach**, so
  an app cannot come to depend on them. Constants are inlined by javac and cannot be fenced.
- **The SDK is held to its own contract** (`:sdk:verifySdkContract`): it compiles against the JDK
  too, and calling a member pico-jvm does not serve failed only at run time, silently for
  `new ArrayList<>(collection)`.
- **A package holds linked classes, not class files** (link layout 4, PAPK v4). The alternative was
  to delete only the framing the roadmap had measured and keep the constant pool's shape; going to
  direct name refs and a renumbered pool cost the same format break and saved about 1.8 times as
  much. The price: the validator can no longer re-derive a table from its class file, so it checks
  the parts against each other, and `--repack` gives back an equivalent class file, not the original.
  `StringDesc` keeps its own ref (4 B a constant) though the literal row has the bytes, so a class
  can be read without its section's literal pool.
- **The vendored TLS client enforces the order of the server's flight** in one state machine
  (`ServerFlight`) rather than by checks spread over the handlers: what was missing was the
  statement that `Finished` needs a verified `CertificateVerify`.

## 2026-10-31: a Toolbar has a menu of its own (amends 2026-10-26)

- **`OptionsMenu` became public with an `@Hide` constructor** so `picodroid.widget.Toolbar` can
  hold one: `getMenu()`, `setOnMenuItemClickListener`, `showOverflowMenu` / `hideOverflowMenu` /
  `isOverflowMenuShowing`. The list dialog moved into `OptionsMenu.show`, which the Activity's
  options menu and the Toolbar share; the menu tells its owner when the visible items change, so
  the overflow button follows `add`, `removeItem`, `clear` and `setVisible`. A Toolbar made the
  action bar still shows the Activity's options menu rather than merging its own items (Android
  merges them); no in-repo app needs both.
- **`setNavigationIcon` draws an `ImageView` over the navigation button**, at its own size and
  centred, so the button stays the touch target and its image needs no scale type (the ImageView
  API is changing on a peer branch). `null` / 0 brings the stock chevron back rather than hiding
  the button: the chevron is the default here, and the listener decides whether the button shows.

## 2026-10-26: the sweep's second round — manifest, DI context, widget shapes

- **The framework launches the entry Activity** after `Application.onCreate`, as Android does; an
  explicit `startActivity` from `onCreate` still wins (qa_life passes extras that way) and a
  manifest-receiver run stays headless. The short manifest form is gone, not deprecated:
  `android:` prefixed attributes only, `xmlns:android` required, picodroid's own `icon` and
  `design-width` / `design-height` stay bare. `<uses-permission>` belongs under `<manifest>`.
- **DI resolves the application through one SDK class,** `picodroid.di.ApplicationContextModule`
  (Hilt's internal name), because generated code may not call an `@Hide` member. An app whose
  manifest names no Application gets a plain one on first injection: never null, as on Android.
  Custom `@Qualifier`s are a compile error until keyed bindings exist, rather than ignored.
- **`ListView.setSelection` moves the keypad focus** to the selected row when a row of the list
  holds it (Android's key-navigation selection), replacing the documented "focus stays put";
  `smoothScrollToPosition` never moves it.
- **Widget shapes:** `ProgressBar(ctx)` is the spinner (Android's default style) and the bar is
  `R.attr.progressBarStyleHorizontal`; layout class code 10 keeps meaning the bar so built PAPKs
  keep their meaning (codes are append-only); `setIndeterminate(true)` on a bar throws rather
  than being ignored. `ImageView.FIT_START` / `FIT_END` fall back to `FIT_CENTER` (LVGL fits
  about the centre). `MotionEvent.obtain(MotionEvent)` is how a listener keeps an event past its
  callback: the runtime reuses one object per dispatch.
- **`Intent.getComponent()`** reads the package through a private static twin of the
  `getPackageName` native (the arm matches the method name on any class) rather than a new
  instance field: `Intent` is slot-addressed.
- **`ScrollView` draws nothing of its own**, as Android's; `hw_vscroll.c` already follows a
  see-through scroller to its first opaque ancestor.

## 2026-10-26: the app bar is a Toolbar the Activity adopts; Back goes through a dispatcher

- **No window-decor action bar.** An Activity gets an app bar the way an Android app under a
  `NoActionBar` theme does: a `Toolbar` in its layout, handed to `setActionBar`. A decor bar
  would be a framework-owned widget on every screen (LVGL pool, flash, a second layout root)
  that most board UIs do not want; `getActionBar()` is `null` until an app asks.
- **Toolbar is Java over `ViewGroup(Context)`, no natives.** It measures and places a chevron
  button, the title (and subtitle) and the overflow button in `onLayout`; nothing new crosses
  into Rust. Its buttons are out of the focus ring: the keys already reach Up and the menu
  through BACK and MENU / a held SELECT, and a focusable chevron at the top of every screen
  would be the first focus stop on a four-key board, where SELECT on it would leave the screen.
- **The overflow is the Activity's options menu**, and a Toolbar has no menu of its own
  (`getMenu`, `inflateMenu`): `OptionsMenu` is package-private in `picodroid.app`, and one menu
  model reached by every board's input is the K9 design. With a bar, the floating touch control
  is hidden; the MENU key and a held SELECT still open the same list.
- **Up finishes by default.** `onNavigateUp` returns to the Activity below: the stack is the
  hierarchy here, and there is no `parentActivityName`. The tap still reaches
  `onOptionsItemSelected` as `R.id.home` first, as on Android.
- **Titles come from `<activity android:label>`,** written to the PAPK as one `label:<class>`
  manifest entry per activity (shrunk with the class under an app map), so labels need no list
  format that a comma or a bar in the text could break. Text or `@string/`, resolved at pack time
  as the application's label is (amended by the round-two merge, same day).
- **Back is androidx's dispatcher, in `picodroid.activity`.** `onBackPressed` hands every press
  to it when one exists (created lazily, so an app that never asks never resolves the class);
  app callbacks run before the fragment pop, which is androidx's order for callbacks added
  after `super.onCreate`. The in-repo overrides of `onBackPressed` became callbacks.

## 2026-10-26: only Android's spellings are public; `@Hide` for the framework's own reach

- **The shortcuts went, the apps moved in the same sweep.** A survey of the in-repo apps found
  that most remaining divergences were apps not using an Android form that existed, kept alive by
  non-Android spellings the SDK still offered: no-Context widget constructors, `Button(String)`,
  `Intent(Class)`, `View.setSize` / `setPosition` as the sizing primitive, `setSpacing`,
  `SharedPreferences.open`, static `NetworkInfo`, `*Manager.getInstance()`, `isSecured`,
  `getLastError`, `setGradient` / `applyTo`, a one-based `DatePicker.setDate`. Deleting them makes
  the compiler (and the contract check) teach the Android form; a deprecation would have taught
  nothing in a tree with no outside users.
- **`@Hide`, not restructuring.** The framework reaches several of these across its own packages
  (`Context.getSystemService` → `SensorManager.getInstance`, `BroadcastReceiver` →
  `WifiManager.getLastError`, `View.setBackground` → `Drawable.applyTo`). Java has nothing between
  package and public, so they stay public with `@picodroid.annotation.Hide("<Android spelling>")`
  and `verifyApiContract` refuses an app reference to one, or to an override of one, with the
  hint. Android does the same with `@hide` and a stubbed `android.jar`; a stub jar here would mean
  a second SDK build for every app. The annotation is compile-only (never embedded) and the
  firmware strip drops it from every member: zero flash.
- **`setLayoutParams` is the sizing primitive.** It applies at once (a parented view re-takes
  size, weight, gravity and margins, a zero field clearing what earlier params set; a parentless
  one is sized now), as Android's `requestLayout` would; `setContentView` applies the root's
  params or `MATCH_PARENT`. `View.setSize` stays as the package-private primitive under it.
- **`picodroid.R`** carries Android's framework row ids (`simple_list_item_1` …, Android's values)
  so `ArrayAdapter`'s Android constructors read as they do on Android; compile-only, like `Hide`.
- **Kept on purpose:** `Executors.mainExecutor()` (decision 2026-08-30; apps prefer
  `getMainExecutor()` / `View.post`), `Executors.mainScheduledExecutor()`,
  `PeripheralManager.getInstance()` (Android Things' own API), `View.close()`.

## 2026-10-20: ListView recycles behind getView/convertView, no RecyclerView

- **Java owns the window, Rust owns the geometry.** The binding loop (`getView`, `addView`,
  the child list) has to run in Java anyway, so a Rust-side decider would still upcall once per
  row and would need a per-list table with a delete hook; instead one deferred `fireScroll`
  per frame while a long list scrolls, two natives, and nothing at all for a list of eight items
  or fewer (`MIN_WINDOW`), which keeps every menu-sized list byte-identical to before.
- **Padding, not spacer children.** The list's `pad_top` / `pad_bottom` stand in for the rows
  outside the window; the theme's `pad_ver 0` / `pad_gap 0` are pinned in `create()`, so a row
  for position *p* is at `p × pitch` whatever the window holds and the click trampoline's
  `lv_obj_get_index(row)` stays the window slot.
- **Rows share one height.** The first row's height is the pitch and later rows are pinned to
  it. Android measures each row; here variable heights would make the padding an estimate and
  the viewport jump on every re-bind. Documented as partial.
- **Keypad order by adjacent swaps.** LVGL's group has no insert-at; `focus_order::sync` walks
  each row to its slot with `lv_group_swap_obj`, which preserves the relative order of the
  widgets around the list. Rejected: driving the rows' selection through `edit_mode.rs` (a
  keypad redesign for one widget).
- **`setSelection` scrolls but does not focus.** Android's selection model is keyed to touch
  mode, which picodroid does not have; scrolling is what every caller wanted.
- **RecyclerView stays out** (as the 2026-08 roadmap decided): the gap it answered was the
  memory cost of a long `ListView`, which is now its window.

## 2026-10-20: a touched class costs nothing; `onTrimMemory`

- **The "count your imports" rule is withdrawn.** Since pack-time class linking (2026-09-28,
  `designs/class-link-2026-09.md`) a framework class costs 16 B of RAM registered and nothing on
  first use; `claudeusage`'s `TimeFormat` is back to `LocalDateTime.ofInstant(..)` with the
  census showing the class table unchanged. Write the readable `java.time` form; the class
  store's RAM half is done and only its flash half remains (`quality-roadmap.md`, G4).
- **`onTrimMemory` levels map to the two pressure tests the framework already has** (LVGL pool
  below 1/8 free, native heap below 1/16): `TRIM_MEMORY_RUNNING_CRITICAL` is delivered before a
  covered Activity is destroyed and once per episode from the event loop; `onLowMemory` means
  the framework is about to destroy a covered Activity anyway. The other levels are constants:
  one app runs at a time, so nothing is ever "hidden" or "background", and a second native
  threshold for `RUNNING_LOW` would double the state machine for a level Android 14
  deprecated. No interest flag: the registry is never empty once an Activity exists and one
  no-op static call per rare episode is cheaper than the bookkeeping. A dropped Java cache
  stops the JVM growing but returns nothing to the native heap (the JVM keeps its capacity);
  dropped views do return LVGL pool, which is what saves a covered Activity.
- **No native-heap round in `qa_trim`.** The JVM's arenas grow by a copying reallocation, so an
  app growing objects hits `OutOfMemoryError` while the native free level is still above the
  trim line (G3 in `gaps.md`); a test can only assert the pool half until the arenas are
  chunked. The native arm stays: it is right for gradual growth and is what the push path
  reads.

## 2026-10-20: the agent harness

- **Direct to `main`, no automated review.** PR-per-task with a review bot (what the storytold
  craft suite runs) was declined: a mostly solo repo with a file-scoped hook, CI and three
  nightlies; review ceremony would cost more than it catches. Revisit when more than one agent
  lands work daily.
- **Never-panic as a ratchet, not a flag day.** Ten crates at zero get the deny attribute now;
  the other eight (99 sites) ratchet down through `scripts/panic-baseline.conf`. Host-side
  crates are excluded: a panic there fails a build or a test, not a board.
- **Crate layers are declared, not inferred.** `scripts/layers.conf` is hand-written and the
  guard checks the graph against it, so a new crate must say where it sits.
- **The scorecard is generated and never hand-edited;** the nightly section is this machine's
  and outside `--check`, so CI and the bench agree on the rest. Android parity is counted at
  the class level (`sdk/android-parity.tsv`); member-level rows can be added where a class is
  tracked member by member.
- **`pdb dump-ui` is a roadmap entry, not built** (`designs/agent-driving-2026-10.md`), by the
  owner's call on 2026-10-20; `sim-shot.sh` stays the UI oracle.
- **Session memory moves into the repo.** Conventions that lived in one machine's memory
  directory are now `.claude/rules/` and the nested `CLAUDE.md` files; a second machine, a
  Codex session or a contributor sees them.

## 2026-10-16: dependency majors stay blocked

- `pio 0.4` (rp235x-hal 0.4 pins 0.3), `rp2040-hal 0.12` (rp-pico 0.9 pins 0.10), RustCrypto
  `hmac 0.13` / `sha2 0.11` / `rand_core 0.10` (embedded-tls 0.19 and p256 0.13 use the old
  ones; bumping `pd-tls` alone duplicates them in flash). `Cargo.lock` stays gitignored: CI
  resolves fresh, the nightly ratchet uses this machine's lock, so a lock refresh is a ratchet
  accept, not a commit. No Dependabot for the same reason: automated bumps would fight the
  ratchet.

## 2026-10-15: the nightly runs at 3 AM, fuzz first

- Moved from 2 AM sim + 4 AM fleet: the sim run had grown to ~93 min and its `net` rows clashed
  with the fleet's listeners on 7000 / 8000 / 8443. One cron entry, three stages back to back:
  `fuzz.sh --nightly`, `sim-run.sh`, `hil-fleet.sh`.

## 2026-10-14: line numbers off on device

- `LineNumberTable`s cost 71.5 KB on the W debug image and are read only by stack traces;
  `--release` and the RP2040 drop them, the `line-numbers` feature (`PICODROID_LINE_NUMBERS=1`)
  brings them back, and it is the only debug-vs-release marker the firmware carries
  (`cfg(debug_assertions)` is off in both device profiles). Host tests keep them on.

## 2026-10-11: keep the 75 MHz display SPI clock, declare it

- The clock was programmed at 75 MHz when 62.5 was asked for (bug scan A2). It works on every
  panel on the bench and the frame time matters more than the datasheet margin; the config now
  says 75 and the comment says why.

## 2026-10-10: the manifest, reflection-lite, the time service

- **F4, the Android-shaped manifest:** `<activity>` / `<service>` children and `android:theme`,
  checked at build time (`papk-pack`, Gradle `verifyManifest`); permissions read and ignored.
- **F2, `Class.forName` / `newInstance` as interpreter prechecks** that run `<init>` as frames,
  so `ViewModelProvider.NewInstanceFactory`, the default `FragmentFactory` and
  `LayoutInflater` construct by name as Android does; no general reflection.
- **F5, a platform time service:** one `timesync` task anchors the clock from `pool.ntp.org`;
  the zone is a user setting (`/system/time`); apps' own SNTP code is gone.

## 2026-10-06: no attribution trailers

- Commits and PRs carry no `Co-Authored-By: Claude` or "Generated with" line; a local
  `commit-msg` hook strips one anyway.

## 2026-09-30: the toolchain is pinned, clippy is back in the hook

- `RUST_TOOLCHAIN` in `ci_checks.yml` (1.98.1) is what CI and the hook lint on; a floating
  `stable` kept producing clippy-only red mains the hook could not see. Bumping it means fixing
  the new lints and re-baselining the size ratchet in the same change.

## 2026-09-15: one interpreting task at a time; the handle table everywhere

- The JVM run lock is a kernel mutex, not scheduler configuration; blocking paths go through
  `unlocked()`. The generation-tagged handle table became every board's default after its soak;
  the `legacy-handle-cast` hatch was deleted 2026-10-17.

## 2026-09-14: the hook is thin; CI and the nightlies are the gates

- `pre-commit` builds nothing by default: guards and formatters, clippy when Rust changed.
  `--full` (mem-diag / sched-diag builds, the shrunk-image check, the size ratchet) is the
  release-cut gate only. When CI goes red on a stage the hook skips, add the stage to the hook
  scoped to the files that can break it (the `sdk` bucket, the embed guards, the leaf clippy leg
  were added that way).

## 2026-09-12: architecture rules become offensive guards

- A fixed architecture-class bug pairs with a text-scan test with a pinned count, a config
  assertion where a number is load-bearing, and, where the property is only visible at run
  time, an opt-in zero-cost monitor with a strict mode the soaks run. `spin_guard`,
  `seam_guard`, `task_affinity`, `cfg_gates`, the ratchets.

## 2026-09-02: the size ratchet is 0 %, and advancing it is consent

- `bench-report.py --ratchet` fails on any flash growth; `bench/parity/ratchet.toml` is advanced
  in the commit that spends the bytes, with a `size:` trailer saying why. Release cuts happen on
  `main` only, after the feature is merged, when the owner says go; a class added between cuts
  stays un-shrunk until the next one.

## 2026-08-31: a compile-time API contract, as a bytecode check

- Apps type-check against the JDK's full `java.*` (`--release 8`); an SDK stub cannot fence it
  (javac ignores it). `verifyApiContract` checks every `java/**` reference an app's classes make
  against `sdk/api-contract.tsv`, generated from pico-jvm's own tables. Zero device bytes.

## 2026-08-30: executor-only concurrency

- No `Handler`, `Looper`, `postDelayed`, `CountDownTimer`, `Timer`, `AsyncTask`: the main loop
  is an executor-driven dispatcher, and the Android pieces are leak-prone and temporally
  coupled. `Executors.mainExecutor()` / `View.post` post to the UI,
  `Executors.mainScheduledExecutor()` delays, broadcasts carry the clock.

## 2026-08: no `android.*` alias layer

- Built and reverted (`6663c4c`). The API is *named* to mirror `android.*`; apps import
  `picodroid.*`. An alias jar would hide which classes exist and cost a second name table.

## v0.9.0: GPL-3.0-only, dual-licensed

- Relicensed from Apache-2.0 (`9407d86`): GPL-3.0-only to the public plus a commercial license;
  contributions under the CLA. New source files carry the GPL SPDX header.
