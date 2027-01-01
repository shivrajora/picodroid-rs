# Dev log

Newest first. One terse entry per landed change or session: what landed (commit), the
numbers, what is still open. Sessions end abruptly; this file plus a green tree is how the next
one picks up. Routine handovers go here; a large one gets its own doc under `docs/` and a line
here. Keep entries to a few lines; the reasoning goes to [`decisions.md`](decisions.md), the
ranked list to [`gaps.md`](gaps.md).

## 2026-12-31 — captures clean up after themselves; detached jobs are systemd units

- **Landed:** `sim-shot.sh` hung forever when `sim.sh` failed before opening the
  control pipe, and left its Xvfb behind when killed (four had run since 2026-10-22). It now
  reports a failed launch with the log tail, and TERM or KILL leaves no Xvfb, simulator or pipe.
- The detached-work recipe (`.claude/rules/bench.md`) is a named `systemd-run --user` unit in
  place of `setsid nohup`: one `systemctl --user stop` ends every child. Checked with a dummy
  job, not yet with a soak on a board.
- **Open:** a running simulator's process name is `Scheduler`, so the `pkill -x picodroid` that
  `CLAUDE.md` and `.claude/rules/testing.md` recommend matches nothing.

## 2026-12-28 — before a 1.0: three fixes, and what a 1.0 would freeze

- **Landed (branch `api-freeze`, five commits):**
  1. TLS: a server that never proved it owned its certificate was accepted, and so was a
     certificate issued by an ordinary certificate; three ways for a server to panic the board.
     New fuzz target `tls_flight`, chain tests in `pd-tls`.
  2. `new ArrayList<>(collection)` returned an empty list (hence `My IP: 0.0.0.0`, and scheduled
     executors that never cancelled). The SDK is now held to its own contract
     (`:sdk:verifySdkContract`).
  3. JDK classes under their JDK names (F3).
  4. The `picodroid.*` signatures diffed against Android 14 and brought in line.
  5. PAPK v4 / link layout 4: no class files in a package or in the firmware.
- **Breaking:** every app needs the new imports and a rebuild; a v3 package is refused.
- **Numbers:** framework section −34 % on both testbenches (−188,408 B rp2350, −100,288 B rp2040);
  flash with the whole round in, against c506380c: rp2350 1,601,472 → 1,408,856 B, rp2040
  1,113,748 → 1,018,560 B (accepted); RAM unchanged. 4,320 unit tests, 95/95 sim rows in each
  shrink mode, six class and package fuzz targets clean for 45 s or more each.
  Hardware: `pdb install` with its deep check and the reject rows on all three boards; https_get,
  http_get, netdemo and qa_ui on the W board; benchmark, qa_lang and qa_oop on the RP2040. The
  RP2040's benchmark TOTAL (shrink) is 281,603 ms against 305,261 ± 3 on the last three nights at
  bf261db5, −7.8 %.
- **Still open:** TLS-11 (tell upstream **before** pushing: the first commit describes the attack).
  The classes added here stay unshrunk until the next release cut. `sysfmt`'s fuzz finding (a
  Wi-Fi record whose `ssid_len` lost a bit can still pass its CRC when the SSID embeds one) and
  menudemo's key race are untouched. What still differs from Android on purpose is in G1.

## 2026-12-27 — LVGL v9.6.1, FreeRTOS+TCP V4.4.3

- **Landed:** both submodules on upstream's latest tags; FreeRTOS-Kernel V11.3.3 and cyw43 v2.0.0
  already were. LVGL v9.6.1 is the allocation-failure and bounds release the 10-31 entry waited
  for: the 168 `LV_*` constants `pd-lvgl-sys` pins, `lv_indev_data_t` and the source list are
  identical to v9.6.0 (C probe), so only comments moved. FreeRTOS+TCP V4.4.3 checks buffer room
  before writing TCP options, closes deferred sockets before the timer walk and cleans up a child
  socket whose window allocation failed; merged clean under the fork's RST-during-connect fix,
  which stays (upstream's #1355 is still open).
- **Numbers:** flash testbench_rp2040 +1,372 B, testbench_rp2350 +1,112 B (accepted),
  pico_display2_w +1,344 B; RAM unchanged on all three. 4,298 unit tests; 80 sim rows (53
  no-shrink, 27 shrink), no failures. Hardware (no-shrink): netdemo, http_get, https_get, qa_ui on
  the W board, qa_life and layoutdemo on the touch kit, qa_life, calculator, navdemo, helloworld
  on the RP2040; http_get with no listener on port 8000 reports `Connection refused` three times
  (the RST fix).
- **Still open:** http_get on the W board failed 15 of 54 nightly runs this month on the old pins
  (`Host unreachable` on the first connect, or `unexpected end of stream` on the POST); one pass
  here says nothing about whether V4.4.3 helps. Watch the nightlies.

## 2026-11-08 — qa_ui's pool in the sim on the W board: a timing gap, not a pool gap

- **Cause:** a temporary `lv_mem_monitor` print beside every `QaUi` line, on the board and in the
  sim with `--board pico_display2_w`. Used blocks matched one for one (78/78 … 958/958) and bytes
  ran 1.49–1.57× (inside `HOST_LV_POOL_PERCENT` 160) up to churn. Then the board freed 70 blocks
  the sim kept: transientUi's ten `LENGTH_SHORT` toasts. They expired during the board's 1.6 s
  churn screen build; the faster sim carried them into treeRooted, the run's pool peak, and
  `LV_ASSERT_MALLOC` spun there. The `[sim] OOM: tried 47360 B` lines around it are `garbage()`
  growing the byte-array arena: the GC answers each one, so they are noise. transientUi now
  cancels its toasts and its short snackbar (the timeout stays churnSnack's to check). New sim
  row: qa_ui on pico_display2_w.
- **Numbers:** LVGL pool peak on pico_display2_w 41,704 → 38,056 B of 48 KB (release); sim W:
  hung past 64,928 → 58,832 of 78,640; sim testbench_rp2350 62,072 → 54,168. `sim-run.sh
  --app qa_ui`: four rows PASS (term + the new W row, both shrink modes); the board PASS.
- **Still open:** a full pool still spins with no log line (`LV_ASSERT_HANDLER while(1)`). Any
  test that leaves timed UI (toast, snackbar, animation) running into a later section depends on
  the runtime's speed the same way.

## 2026-11-08 — the app bar's follow-ups: Toolbar menu, navigation icon, a fragment's Back

- **Landed:** `Toolbar.getMenu()` / `setOnMenuItemClickListener` / `showOverflowMenu` /
  `hideOverflowMenu` / `isOverflowMenuShowing` (a standalone bar's own menu; `OptionsMenu` is
  public with an `@Hide` constructor and owns the list dialog the Activity's menu shares),
  `Toolbar.setNavigationIcon(int | Drawable)` / `getNavigationIcon` and
  `ActionBar.setHomeAsUpIndicator`. appbardemo's draft screen has a format bar with its own menu
  and a `res/drawable` close icon; qa_ui's `toolbarMenu` section; fragmentdemo checks a callback
  added with a fragment's view lifecycle owner (before the pop, gone with the view). Why:
  decisions 2026-10-31.
- **Numbers:** sim rows appbardemo, qa_ui, menudemo, fragmentdemo PASS in both shrink modes.
  Flash: testbench_rp2040 +1,120 B (Activity / OptionsMenu; Toolbar is not on that board),
  testbench_rp2350 +3,992 B (re-measured on main after round two, accepted). Not run on
  hardware.
- **Still open:** XML `<Toolbar>` needs a layout class code (res.rs); no
  `inflateMenu` without a `MenuInflater`; a Toolbar made the action bar does not merge its own
  items.

## 2026-11-08 — nightly triage (2026-10-31): qa_ui on the W board, qa_life on the touch kit

- **qa_ui** (pico_display2_w, FAIL since c66b52d3, 2026-10-27): LVGL's pool ran out after
  churn's 241-view screen and the UI task spun in `LV_ASSERT_MALLOC` (gdb in the sim with
  `--board pico_display2_w`: `lv_obj_class_create_obj`); the app bar section's Toolbar stayed in
  the tree for the rest of the run. `appBarLaidOut` now removes it.
- **qa_life** (pico_touch_kit, FAIL since c66b52d3): `Thread.start` refused a 16 KB stack (heap
  free 36 KB, largest block 14 KB); `T.later` spawned a thread per service step. One timer thread
  now serves every `later` (no `mainScheduledExecutor` on testbench_rp2040), leaving after the
  report. Nothing in c66b52d3 leaks native heap; the margin was already 14.4 KB on 10-12.
- **Numbers:** HIL both shrink modes (the 10-31 nightly's shrink pass ran the working tree; the
  no-shrink side re-run by hand): qa_ui 325/0 on pico_display2_w, qa_life 80/0 on pico_touch_kit;
  the rest of the nightly green on all three boards. Sim: qa_life 80/0 on testbench_rp2350,
  pico_touch_kit, testbench_rp2040; qa_ui 319/0 on testbench_rp2350. The nightlies of 11-01..11-08
  ran these edits from the main checkout before they were committed: both rows PASS every night,
  both modes.
- **Still open:** the sim with `--board pico_display2_w` still fills the pool at treeRooted's
  Snackbar, with or without the app bar sections, while the board passes: a pool divergence to
  chase (closed the same day, entry above: toasts left to time out). A full pool is still a
  silent spin (`LV_ASSERT_HANDLER while(1)`), not a log line.

## 2026-10-31 — the Android-idiom sweep, round two: manifest, DI context, the last spellings

- **Landed:** the short manifest form is gone (`android:` attributes only, 113 manifests
  converted) and the framework launches the entry Activity after `Application.onCreate` (30 apps
  lost their `startActivity`, 17 Application classes deleted); Hilt's `@ApplicationContext Context`
  and `Application` in the DI graph (picoclock, picoenvmon(_kt) modules take it); `LinkProperties`
  / `LinkAddress`; `Intent.getComponent`, `Context.getSystemService(Class)`, `Notification.extras`,
  `DisplayDebug.setContentView` / `renderFrame`, `ArrayAdapter.setNotifyOnChange`; `GestureDetector`
  in Android's shape (fling fixed), `ProgressBar(ctx)` the spinner, `ImageView.ScaleType`;
  `ListView.addItem` / public `Spinner.setItems` deleted; `ScrollView` transparent;
  `ListView.setSelection` moves the keypad focus. Merged with main's app bar: `<activity
  android:label>` may now be `@string/`, resolved at pack time like the application's. The settings
  sim lane taps the Toolbar's up chevron (main's app bar left it tapping the title). Record:
  [`android-idiom-sweep-2026-10.md`](android-idiom-sweep-2026-10.md); why: decisions 2026-10-26.
- **Numbers:** sim matrix 247 PASS / 44 SKIP on the pre-merge tree (menudemo timed out in both
  modes, a flake main's nightly shows too; size lane = the worktree's doubled `-Tlink.x`); after
  the merge appbardemo, qa_ui, picoclock, launcher (6), settings, settings-wifi (4), pdb PASS in
  both modes; `test.sh` green; every app builds, verifies its contract and manifest. Flash:
  testbench_rp2040 +6,492 B (94 %, 68 KB free; GestureDetector is ~4.7 KB of the class growth),
  testbench_rp2350 +7,612 B, accepted. Not run on hardware.
- **Still open:** the list at the end of the record (headless apps hear no `NetworkCallback`, the
  entry Activity's `getIntent()` is null, `icon` names an `assets/` file, `setIndeterminate(true)`
  throws on a bar, `FIT_START` / `FIT_END` draw centred, the menudemo key race).

## 2026-10-31 — FreeRTOS-Kernel V11.3.3

- Kernel V11.3.2 → V11.3.3 (clean tag). Its one code change guards `xQueueSelectFromSet`,
  which `configUSE_QUEUE_SETS 0` compiles out: A/B flash and RAM byte-identical on both
  testbenches (rp2040 1,104,764 B, rp2350 1,588,756 B); sim smoke, pre-commit green.
- LVGL v9.6.0, FreeRTOS+TCP V4.4.2 and cyw43 v2.0.0 are upstream's latest tags. Still open:
  LVGL `release/v9.6` carries untagged allocation-failure fixes (draw task, mask, transform
  buffers, fs drive removal); take them with v9.6.1.

## 2026-10-26 — the app bar and Back: Toolbar, setActionBar, OnBackPressedDispatcher

- **Landed:** `picodroid.widget.Toolbar` (Java over `ViewGroup(Context)`: chevron, title,
  subtitle, overflow), `picodroid.app.ActionBar` via `Activity.setActionBar` / `getActionBar`,
  `getTitle` / `setTitle` / `onTitleChanged` from `<activity android:label>` (new `label:<class>`
  manifest keys through ManifestSchema → papk-pack → `resources::activity_label`, native
  `Activity.nativeGetLabel`), the up button through `onOptionsItemSelected(R.id.home)` then
  `onNavigateUp` (default `finish()`), the options menu as the bar's overflow (floating control
  hidden), and androidx's `OnBackPressedDispatcher` / `OnBackPressedCallback` in
  `picodroid.activity`, which `onBackPressed` now goes through. Settings (all nine screens,
  Android-form manifest with labels), picoclock and the launcher migrated; no `onBackPressed`
  override is left in the repo. New `appbardemo` + sim row; qa_ui `appBar` / `backDispatch`
  sections (QaUiActivity is 52 B under the 64 KB class limit). Why: decisions 2026-10-26.
- **Numbers:** sim rows appbardemo, qa_ui (319 checks), picoclock, fragmentdemo, keydemo, qa_life
  PASS in both shrink modes; `test.sh` green. Flash: testbench_rp2040 +6,764 B (Toolbar and
  ActionBar excluded there, ~8 KB), testbench_rp2350 +13,304 B (accepted). Not run on hardware.
- **Still open:** weather's page headers stay hand-built (a per-page caption with a status, not
  an app bar); no `setNavigationIcon`, Toolbar menu of its own, XML `<Toolbar>`, `@string/`
  labels; settings-uninstall HIL row unchanged in coordinates but not re-run on a board.

## 2026-10-26 — the Android-idiom sweep: shortcuts deleted, every app migrated

- **Landed (`6d213518`):** the SDK's non-Android spellings are gone (no-Context constructors, `Button(String)`,
  `Intent(Class)`, public `setSize` / `setPosition`, `setSpacing`, `SharedPreferences.open`,
  `ScanResult.isSecured`, one-based `DatePicker.setDate`, `setGradient` and chaining,
  `TimePicker.setTime`, `AlertDialog.Builder()` / `Notification.Builder()`); framework-internal
  members (`*Manager.getInstance()`, static `NetworkInfo`, `getLastError`, `Drawable.applyTo`,
  `Display.getInstance`) carry `@Hide` and `verifyApiContract` refuses them with the Android
  spelling. `setLayoutParams` applies at once. Every example and system app migrated; picoclock,
  picoenvmon(_kt), weather, askclaude, calculator and the tutorials got `res/`, ViewModel /
  LiveData, `NetworkCallback` and long-form manifests where they fit. Record and follow-ups:
  [`android-idiom-sweep-2026-10.md`](android-idiom-sweep-2026-10.md); why: decisions 2026-10-26.
- **Fixed on the way:** picoclock's alarm never sounded on the touch kit (its `Buzzer` opened the
  board-reserved GP13; now `ToneGenerator`, sim-verified, not yet heard on the board); a post or
  schedule from `Application.onCreate` was dropped (the main queue started after it).
- **Numbers:** sim matrix 248 PASS / 44 SKIP at `9554efcd` (menudemo[shrink] timed out once, a
  known flake: 6/6 on rerun; the size lane failed on the worktree's doubled `-Tlink.x`, measured
  by hand). Flash: testbench_rp2040 −1,192 B, testbench_rp2350 +1,076 B (accepted). `test.sh`
  green. Not run on hardware.
- **Still open:** short-form manifests in ~100 demo apps; no Context in the DI graph (apps hold
  the Application statically); no `LinkProperties` (the sim's `WifiInfo` IP is 0); the spellings
  listed in the record's follow-up 4.

## 2026-10-25 — nightly triage: qa_ui on the W board, qa_trim on the touch kit, the size ratchet

- **qa_ui** (pico_display2_w, ERROR since 2026-10-23): a BusFault in `lv_style_set_prop` after
  the churn section's 241-view screen. U1's AT_MOST cap wrote `max_width` plus its record prop on
  every content-sized `LinearLayout` child, a local style each; the 48 KB pool ran out, LVGL 9.6's
  `get_local_style` returned NULL and `lv_style_set_prop` read the style from address 0 (the
  bootrom; `LV_USE_CHECK_ARG` is 0). `cap_content_kids` now caps only a child that overflows its
  room or already carries the cap. HIL green both shrink modes; gesturedemo's hint still wraps.
- **qa_trim** (pico_touch_kit, FAIL since its first night 2026-10-21): the JVM's fields arena
  could not grow 53 → 55 KB on a fragmented heap (127 KB free, largest block 54.5 KB) before the
  64 KB pool reached its eighth; the OutOfMemoryError cancelled the periodic task silently and
  the run hung. Reproduced in the sim with `--board pico_touch_kit`. The cached labels now share
  one ~290-char String and carry padding and a background (pool bytes with no Java object behind
  them), four a step: the touch kit trims at 92 views against the 157 its heap held, display2_w
  at 68; an OOM in a step is a FAIL, not a hang, and the run logs `views at trim`. HIL green on
  both boards, both shrink modes.
- **size-ratchet** (sim, FAIL since 2026-10-23): the U1–U10 round's growth was never accepted;
  accepted with this fix: testbench_rp2040 +4,028 B, testbench_rp2350 +4,008 B (+52 / +16 of it
  this fix).
- **Still open:** the native trim arm reads free bytes, so a fragmented heap OOMs the JVM with
  no `onTrimMemory` (qa_trim on the touch kit); an arm on the JVM's emergency GC or the largest
  free block would see it. Any pool-full `lv_obj_set_local_style_prop` faults the same way.

## 2026-10-22 — the UI-rendering QA's ten findings, fixed

- **Landed:** one commit per finding on `main`, `e556d132..f49c5f90`. `LinearLayout` caps a
  content-sized child with Android's AT_MOST (`max_width` / `max_height` of the cross-axis room,
  so a long label wraps and shrinks back; U1). `SeekBar` reserves its thumb's overhang as padding
  (U2; the CheckBox / RadioButton part was a misread, retracted on a pixel read). `ScrollView`'s
  thumb is the theme's 40 % again (U3). A never-sized `ViewGroup` child takes
  `generateDefaultLayoutParams()`, mirrored from Android per container; `LinearLayout.setOrientation`
  is Java over `nativeSetOrientation`, `getOrientation()` added (U4). `AlertDialog` buttons fit
  their row and the row never scrolls (U5); the card is content-sized and centred by alignment, a
  dialog with no buttons has no row, `board-lib.sh::settings_dialog_ok` derives from the 126 px
  message card (U6). `GridLayout` measures content tracks itself, margins included, on
  `LV_EVENT_CHILD_CHANGED` (U7). `TimePicker` rollers fit the 100 px picker (14 px line space) and
  get `events::groups::key_focus_border` (U8). The matrix says choice rows carry no check mark
  (U9). The fit walk stops at a button and a roller (U10; the layoutdemo half retracted).
- **Also:** `PICODROID_SIM_TREE=1` dumps the live widget tree after the `[layout]` line (sim
  only; it settled both retractions). `pd_lvgl_sys::style_num` reads a numeric style property
  through the cascade (unsafe: picodroid-core 327 → 324, the FFI crate 21 → 22). The wifi
  scan-table test lock's spin carries a `spin-ok` marker (test.sh had failed on it since
  2026-10-20). Rows: `gesturedemo` and `ellipsizedemo` pin `[layout] fit ok`.
- **Verified:** a capture per finding (before/after against the round's), `test.sh` green, and
  the sim rows of the apps touched (listed in the results doc's outcome paragraph).
- **Still open:** nothing from the round. The nightly cron is restored.

## 2026-10-22 — simulator QA: UI rendering across the apps

- **Ran:** 160 captures over 42 apps on four panel geometries, looking for cut text, clipped
  widgets and spacing; the nightly cron was paused for the night (restore: drop the `# PAUSED`
  prefix in `crontab -e`). Results and the fix shapes in
  [`qa-ui-render-2026-10-22-results.md`](qa-ui-render-2026-10-22-results.md); captures under
  `build/qa/ui-render-2026-10-22/shots/`.
- **Found:** five medium (a `wrap_content` TextView cut instead of wrapped, CheckBox / Radio /
  SeekBar drawn past their left edge, the opaque scrollbar track over a scrolling column's last
  glyphs, an unsized nested ViewGroup at 160×160, a three-button dialog's row scrolling under its
  buttons), three low (dialog card height by formula, a GridLayout column short of its margins,
  the TimePicker's focus sliver), two notes. Nothing committed but the doc.
- **Still open:** nothing: every finding closed the same evening (the entry above).

## 2026-10-20 — ListView recycles a window of rows

- **Landed:** `ListView` keeps only the rows in view plus one beyond each edge alive and hands a
  row that scrolls out back to `getView` as `convertView` for the one scrolling in; the list's
  own padding stands in for the rest, a deferred `fireScroll` (new `dispatch_sites` row) slides
  the window, and `focus_order.rs` (pure, 8 host tests) keeps the keypad group in child order
  with `lv_group_swap_obj`. Lists of eight items or fewer are built whole, as before.
  `setSelection`, `smoothScrollToPosition`, `getFirstVisiblePosition` / `getLastVisiblePosition`
  / `getPositionForView`, `ViewGroup.detachViewFromParent` / `attachViewToParent`; two fixes:
  `addView(existingChild, lastIndex)` never moved the widget, and a focused adapter row never
  scrolled into view (only `lv_button` rows carry `SCROLL_ON_FOCUS`), so DOWN past the last
  visible row wrapped the focus; rows now scroll themselves in, since LVGL's own scroll-into-view
  counts the list's padding as an inset. Design:
  `designs/listview-recycling-2026-10.md`.
- **Numbers:** qa_list's 200-item list on a 320×240 panel keeps 10 rows alive (12 built, the
  two over-measured before layout are freed) and re-binds on a drag and on twelve DOWN presses;
  qa_ui's 60-row fixture holds an 8-row window, `setSelection(30)` and a smooth scroll to 59
  land where they should, 282 checks green in both shrink modes. picoenvmon History lists its
  whole 60-sample ring, opened on the newest. Flash: +5,620 B on testbench_rp2040 (+48 B RAM, the scroll ring) and +5,420 B on
  testbench_rp2350, ratchet accepted.
- **Rows:** `qa_list` ×2 (testbench by touch, pico_display2_w by keys; the key presses are
  paced 0.2 s apart because a burst collapses in the button debouncer), `qa_ui`'s
  `listRecycling`. Rows share the first row's height (documented divergence).
- **Merged** to main `ba565e3f` on 2026-10-21; bench-verified the same morning (History rows
  8 of 60 on the W slot, keys walk, dialog).
- **Still open:** a `test.ctrl` for picoenvmon History in the sim (one script must serve a keys
  board and a touch board; the logger yields a sample a second, so a 20 s wait would do);
  `OnScrollListener`, header / footer views, choice modes; sim-run writes both rows of one app
  in one shrink mode to the same log file (pre-existing).

## 2026-10-20 — gap-review housekeeping

- **Docs only, from the 2026-10-16 gap review's drift list:** `android-parity-roadmap-2026-08.md`
  corrected in place (T1.9 done, `getString(int, Object...)` and styles landed, the
  `ScheduledExecutorService` row) with a dated amendment; the weather and askclaude READMEs and
  Javadoc no longer claim an `SntpClient` anchor the F5 time service replaced on 2026-10-09;
  picoclock's `Clock.floorDiv`/`floorMod` delegate to `Math` instead of claiming it lacks them.
- **Still open:** nothing from this round; the code-side drift (picoenvmon and the system apps
  predate `res/`, `NetworkCallback` and `getLaunchIntentForPackage`) stays under gaps G11.

## 2026-10-20 — the per-class RAM rule withdrawn; `onTrimMemory`

- **Finding:** the gap analysis's "each touched class costs 3 KB of RAM" (and the class-store
  item it pointed at) was stale since class-link (`f5d93245`, 2026-09-28): a registered class
  costs 16 B, touched or not. `claudeusage`'s `TimeFormat` is back to
  `LocalDateTime.ofInstant(..)`; the mem-diag census before and after is the same line
  (350 classes, `tableB~=5612`, `nused` 177,872 B). G11 of the claudeusage roadmap closed; the
  roadmap entry now carries only the flash half, sized by `framework_class_file_framing`
  (`class_metadata_tests.rs`): 132 KB of class-file framing in the host corpus, 22–25 % of the
  section, a G4 lever (row 9b), not built.
- **Landed:** `ComponentCallbacks` / `ComponentCallbacks2` (`onTrimMemory`, `onLowMemory`, the
  `TRIM_MEMORY_*` constants), `Context.registerComponentCallbacks` / `unregisterComponentCallbacks`;
  `Activity`, `Application` and `Service` implement them, with a Java-side registry in `Context`
  and one dispatch site (`Context.fireTrimMemory`). `TRIM_MEMORY_RUNNING_CRITICAL` is delivered
  from the event loop once per episode (`memory_pressure.rs` arms: native heap below 1/16 free
  through the new O(1) `native_heap_free_bytes` hook every turn, the LVGL pool below 1/8 every
  8th frame) and at an Activity launch before a covered Activity is reclaimed; `onLowMemory` when
  one still has to go. `Service.performDestroy` trampoline (so a base-class `onDestroy` is found).
  Sim verb `memtrim <level>`. `qa_trim` row (sim, `rp2350,rp2350b` on the bench). Decisions in
  `decisions.md`; matrix, `api/ui.md`, `api/services.md`, parity tsv updated.
- **Numbers:** flash +4,872 B on `testbench_rp2040` (1,084,672 → 1,089,544) and +5,144 B on
  `testbench_rp2350` (1,559,804 → 1,564,948), static RAM ±0, ratchet accepted; `test.sh` both
  lanes, `pre-commit`, the helloworld smoke, and the `reclaimdemo`, `qa_life` and `qa_trim`
  rows in both shrink modes green in the sim. Not yet run on the bench.
- **Native round, tried and dropped (same day):** growing a chain of small objects reached
  `OutOfMemoryError` with 52 KB free — the field arena's copying reallocation asked for
  53 KB — before the native free level ever crossed the 1/16 line, so the native arm cannot
  precede that OOM. Recorded under G3 in `gaps.md` (chunked arenas); `qa_trim` asserts the
  pool half only.
- **CI:** the `Testing` job failed on `4d3cf69f` in two `hal::wifi` scan-table tests that share
  one `static mut` table across parallel test threads (a pre-existing flake; 21/21 locally,
  three runs): they now take a test-local lock.
- **Still open:** chunked arenas (G3); the `onTrimMemory` levels other than
  `RUNNING_CRITICAL` stay constants by decision.

## 2026-10-20 — the agent harness round

- **Landed (uncommitted at the time of writing):** `CLAUDE.md` rewritten as the orientation
  guide (map, golden rules, picking work, definition of done, parallel agents), `AGENTS.md`
  symlinked to it, nested `CLAUDE.md` in seven areas, `.claude/rules/{code-style,java-sdk,testing,bench}.md`
  promoted from one machine's session memory into the repo.
- **New guards:** the panic ratchet (`check-source-guards.sh --panics`,
  `scripts/panic-baseline.conf`: 99 sites across eight crates) with
  `#![deny(clippy::unwrap_used, ...)]` on the ten crates already at zero and a `clippy_leaf`
  leg in pre-commit and CI; crate layering (`scripts/layers.conf`, `check-layers.py`, L0–L5 +
  host + test); `scripts/scorecard.py` generating `docs/scorecard.md` (`--check` in pre-commit
  and CI) with `sdk/android-parity.tsv` as the first measured Android-parity number: 54.5 %
  of 229 listed classes, floor 54.0.
- **New docs:** `docs/gaps.md` (G1–G16, ranked), this log, `docs/decisions.md`,
  `docs/designs/agent-driving-2026-10.md` (not built: `pdb dump-ui`, `expect-ui`, the driving page).
- **Still open:** commit and push when asked; G2 (agent-driving) is roadmap only by decision;
  the promoted memory files are deleted from the memory directory, the rest stay.

## 2026-10-19 — fuzz ring 2, java.lang.Thread, layouts and the everyday members

- Fuzz ring 2 (`79054425`, merged `4a5b242f`): eleven new targets (26 in all), the leaf crates
  `pd-codec` / `pd-protobuf` / `pd-pdb`, `RxBuffer` and `scan_region` seams; fixed
  `inflate_scan::frame_offset` overflow and a chunked-body payload loss. Flash −812 B rp2040,
  −2,672 B rp2350. `fuzz.sh` names the host triple on every call (`82f9c405`: CI's prebuilt
  cargo-fuzz is musl).
- `picodroid.concurrent.Thread` is `java.lang.Thread` (`791716b1`);
  `Thread.UncaughtExceptionHandler` compile-only and pre-commit runs the embed guards
  (`1f571977`, 2026-10-20).
- The everyday-members round (`2092249e..86a26130`): `getContext` / `post` / `onTouchEvent`,
  custom `ViewGroup` + `onLayout`, `isNaN`, `StringBuilder` editing, `java.util.function`,
  `onKey` with keyCode, `Lifecycle` enums + observers, `MediatorLiveData`, `java.io` stream
  types, `EditText extends TextView`. `layoutdemo` gained a custom `FlowLayout` (`d784e90d`).
- Layouts (`6f549b71`, 15 commits): `GridLayout`, `RelativeLayout`, the `LinearLayout` solver
  with per-child gravity and Android weights; ratchet +33 KB accepted. Release v0.39.0
  (`ed03b460`).
- **Open:** `Link::from_raw` under Miri; a week of nightlies on the new targets.

## 2026-10-18 — broadcasts

- Android broadcasts (`305f0dfd`): `BroadcastReceiver`, `IntentFilter`, `sendBroadcast`, the
  system actions as one bitmask upcall per frame, `PendingIntent.getBroadcast`, manifest
  `<receiver>` via headless runs; the three apps that polled the clock now receive
  `ACTION_TIME_TICK`. `check-shrunk-image.sh` learned prefixes and adjacent pending names
  (`09af785b`, `47bb7096`). Release v0.38.0 (`e02bae5d`).

## 2026-10-17 — tree-owned listeners and the build budget

- View listeners are fields of the view, bound through the handle table; the 32-per-kind native
  tables and the `legacy-handle-cast` hatch are gone; `AlertDialog` / `Snackbar` held while
  shown. The 250 ms screen-build budget replaced the 50 ms line; one-native inflate
  (6.1 → 2.3 ms per view on the RP2350); Settings, Launcher, picoclock and claudeusage build in
  `onCreate` (`b2c5f39a..9940d41d`). HIL and 34 sim rows green.

## 2026-10-16 — dependency bumps

- FreeRTOS+TCP V4.4.2, kernel V11.3.2, minifb 0.29; `strcasecmp` shim for the W boards;
  ratchet accepted (`2e451394`, +2,652 B rp2040 / +2,940 B rp2350 from the refreshed lock).
  Blocked majors recorded in `decisions.md`.

## 2026-10-15 — fuzzing, nightly variants, coverage, the unsafe review

- 15 cargo-fuzz targets + stable replay (`92de9913`); a GC-stress pass and a strict mem-diag
  soak in `sim-run.sh` (`8a8aaf92..6d8860d3`), which found a push-rooting gap and a
  thread-terminate ABA; coverage tooling (`39ecb15b`: `coverage.sh` unit + `--sim`, a
  report-only CI job); unsafe reduction round 2 (`f7652f0d`: 980 → 517 blocks, 0 undocumented);
  UR-1..15 fixed and verified (`7a083084`, `cad6ab70`), with the C shim byte store and the
  `test.sh` compile break found on the way.
- **Open:** the coverage ratchet is not gating; the `spidemo` hw row; rejoin on a dead bus.

## 2026-10-14 — flash structure and the device serial

- Line numbers off on device (−71.5 KB on the W debug image), LVGL stubs (−6.8 KB), a
  `board:debug` trend row (`0d21d0af..2b61d750`); the float-formatting rewrite cost +3.2 KB and
  was reverted. Per-device serial in USB, the PING greeting and `Build.getSerial()`; `pdb`
  picks devices adb-style (`e5d84a9f..daed5224`), fixing the `pdb-install` HIL flake.

## 2026-10-12 to 13 — flash and dispatch

- HIL fixes 1–4 (`5c35278e`: early exit, touchless launch SKIP, no per-row core rebuild);
  the section Utf8 pool (`6c205169`, −42 KB rp2040 section); hash-keyed native dispatch
  (`3b654785`, memcmp 868 → 267, −9.3 / −9.8 KB); the duplicate-code campaign (14 commits,
  −31,964 B rp2040 / −42,472 B rp2350).

## 2026-10-11 — bug scan follow-ups

- A1–A4 + C10c pushed (`2ab9d250..14cedd99`); nightly before / after rp2040 28 → 0 failures.
  `pico_display2_w` debug link overflowed in CI: `app_region_kb` 1280 → 1024 (`1112ddbf`).
  Bench handoff: `bench-handoff-2026-10-11.md`.
