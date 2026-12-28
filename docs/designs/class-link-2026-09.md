# Pack-time class linking and faster method dispatch (2026-09)

Status: **landed** (2026-09-28/29, f5d93245), with three later rounds on the
same format: 2026-09-30 (literals, slots), 2026-10-13 (one name pool a
section) and **2026-12-28 (no class files, PAPK v4: "Fourth round")**, which
is the current layout.
Steps 0–5 and 6a landed: negative caching, `crates/class-link`, PAPK v2
with the framework as a class section, `Parsed` gone, hash-based resolution
over a sorted class index, the descriptor-first invoke, the native claim
hint. 6b was dropped on the CPU profile below. Every step was gated by
`scripts/test.sh` (both shrink lanes), the helloworld sim smoke and
`scripts/pre-commit`, and measured on the bench.

**Outcome, testbench_rp2350, release + `--shrink --shrink-app`:** the
benchmark's TOTAL fell 21.6 % (123,619 → 96,955 ms), a virtual call 28 %,
an interface call 25 %, a call on a class-file-less builtin 66 %,
`object_allocation` 40 %, `string_operations` 48 %; the deterministic
parity build's wall −13.8 % (shrink) and −18.7 % (no-shrink) with the
interpreter executing the same instruction stream. Memory on the
claudeusage History page: the JVM arena in use −81 KB (266,200 → 185,112 B)
and the device's free heap +52 KB (115,824 → 168,192 B), the parsed class
metadata gone and the class table 4.5 KB. Cost: +125 KB of RP2350 flash
(617 KB still free), +59 KB on the RP2040 (whose app region moved from 1024
to 768 KB, leaving 215 KB free), papks +19…30 %. Results are filled in as each step lands.

## Why

Every Java invoke resolved by *name*. `op_invoke` decoded the constant-pool
`Methodref` chain (about ten XIP flash reads), validated UTF-8 three times and
walked the descriptor (`count_args`) *before* probing the resolve cache, so a
cache hit still paid all of that. On a miss, `find_class` was an FNV hash plus
a linear scan over ~250 loaded classes (~8 µs on the RP2350) and `find_method`
byte-compared names read from flash. Failed resolutions were never cached, so
every call on a class-file-less builtin (`String`, `StringBuilder`, `Integer`,
`ArrayList`, `HashMap`, the `Object` fall-through) paid three or four
`find_class` scans *per call*. The native dispatch memo remembered only which
module claimed a site; the module then ran 40–90 string compares (graphics).
And the per-class parsed metadata (`Parsed`) was the largest heap consumer:
~76 KB on the RP2350 for claudeusage's History page.

We own the `.papk` format and the framework-class embedding, and nothing is
deployed, so the class files can carry **link tables** — the whole parsed
record plus a signature hash per method, a hash per superclass and interface
name, and a 4-byte descriptor per `Methodref` — and a **sorted class index**,
built once at pack time (apps) and firmware-build time (framework) and read in
place from flash. Combined with negative caching and a descriptor-first hit
path, resolution stops touching constant-pool UTF-8 on the hot path,
`find_class` becomes a binary search, and the parsed-metadata RAM goes away.

Decisions: the papk format change is required (major bump, no legacy path —
nothing is deployed); RP2350 UI apps are the primary target (RAM-neutral or
better; flash has room), RP2040 must still build and fit; framework classes
get exactly the same tables, index, reader and dispatch optimisations as app
classes, by construction (one container format, one loader); benchmarks are
measured in the real-world configuration, `--release --shrink --shrink-app`.

## The link table (`crates/class-link`)

> **Amended 2026-12-28.** The layout is version 4 now and is documented where it is
> implemented, in `crates/class-link/src/layout.rs`; what follows this note was written for
> versions 1 to 3, when a table stood beside its class file. "Fourth round" below has the
> differences.

One table per class, little-endian `u16` words, 4-byte aligned, stored right after its class
bytes: a header, one word per constant-pool entry, the packed tags, then fixed-width records for
fields, statics, interfaces, methods and `Methodref`s. Layout version 2 (2026-09-30, "Second
round") added the fields' slot and kind, `super_idx` and the String descriptors; version 3
(2026-10-13, "Third round") turned the name offsets into `Utf8` refs and added the pool words.
Three kinds of word name something in the *section* rather than in the class (a `StringDesc`'s
literal id, `super_idx` and the pool's place), so a class alone does not determine them: the
section builder fills them in, and `ClassSection` checks each against the section.

The superclass is stored as written (`java/lang/Object` included) and the runtime recognises
Object by its hash, so the builder needs no knowledge of the shrunk spelling.

Hashes are 32-bit FNV-1a (`class_link::name_hash`, the same function
`pico_jvm::class_file::name_hash` always computed), over the names as the
class file spells them; under `--shrink` the files are already renamed when
they are linked, so the hashes match what the runtime computes over its own
shrunk constants. `sig_hash(name, desc)` is the FNV-1a of `name ++ desc`.

The builder and the validator run the *same* derivation of the table from the
class bytes (`class_link::classfile::derive`): the builder writes each word,
the validator compares each word after cross-checking the constant-pool words
against an independent walk of the pool. A table that validates is exactly
what the builder would have produced. The builder also refuses what the
runtime could not rely on: a `Methodref` whose parts are the wrong kind, an
unparseable descriptor, a member whose name is not `Utf8`, and any class,
member or descriptor name that is not valid UTF-8 (the runtime reads those
without re-checking).

## The class section

The payload of a PAPK `CLSS` section and, byte for byte, the framework corpus
embedded in firmware — one reader serves both:

```text
[u32 class_count][u32 index_off][u32 pool_off][u32 pool_len]
directory: class_count × { u32 class_off, u32 link_off }   (both 4-aligned)
records:   per class: pooled class bytes, pad to 4, link table, pad to 4
index:     class_count × IndexEntry { u32 hash, u16 idx, u16 0 }, at index_off
           (8-aligned), sorted by (hash, idx); no two entries share a hash
literals:  [u32 lit_count], then lit_count × { u32 hash, u32 off, u16 len,
           u16 flags }, right after the index (layout version 2)
pool:      at pool_off to the end: [u16 BE len][bytes] entries, each padded
           to 4, entry 0 the empty string (layout version 3)
```

The literal pool is the set's `String` constants, each distinct byte string
once, in order of first appearance. A row points at the bytes where they
already are, in the `Utf8` pool; `hash` is the string's `hashCode()`,
`flags` bit 0 says the bytes are valid UTF-8.

Two names in one set that hash alike are refused at build time (the set could
not be searched by hash alone); so are two equal names.

## Landing order and gates

| step | change | gate |
|---|---|---|
| 0 | baselines (below) | — |
| 1 | negative caching + `PRECHECK` flag + `find_class` counter | `find_class=` ≈ 0 on warm spans; `insns` identical; `builtin_dispatch` faster |
| 2 | `crates/class-link`: table, builder, validator, section, index | crate tests; every SDK class and every example papk links |
| 3 | papk v2 + framework CLSS blob + runtime cutover (`Parsed` deleted) | tests both lanes; parity counters identical; parsed metadata → 0 |
| 4 | class index + hash-based `find_method` / chain walks | `resolve_us` ↓; one `method_name` read per hit (test) |
| 5 | descriptor-first `op_invoke` hit path + smalls | `invoke_us/invokes` ↓; DWT profile |
| 6 | native dispatch: claim hint (6a); hash-matched module `match` (6b) **dropped** — see the profile | inherited natives skip the re-walk (test); 6b: ≤ 0.4 % of a graphics workload's CPU |
| 7 | this document's results | — |

## Post-commit fix: the W boards' debug image (2026-09-29)

`flash.sh --board pico_display2_w --app claudeusage` (debug: no name shrink,
line numbers, no LTO) stopped linking after f5d93245 — 77 KB over the
2048 KB program region, which the release + shrink image (1,992 KB) had
masked. The three W boards carry the radio firmware, the net stack and TLS
(~500 KB more than the testbench image), so their debug builds had ~46 KB
of headroom before the tables arrived. Fix: `app_region_kb` 1536 → 1280 on
`pico_display2_w`, `testbench_rp2350w` and `pico_enviro_mon_w` (program
region 2304 KB; eight claudeusage-sized apps still fit). The debug image is
2,173,900 B, 185 KB under the new region. Non-W boards are unchanged. Not
caught before the commit because CI links only the testbench boards and
`cargo clippy` for the others does not link — a `build.sh` row for one W
board in debug is the missing gate.

2026-10-11: that gate fired. The debug image had crept to 2,350,444 B of
2,359,296 (8.8 KB of headroom at 84419d14) and the October bug-scan rounds
added ~13 KB over 51 fixes, so the `pico_display2_w` link overflowed by
4 KB. Same lever again: `app_region_kb` 1280 → 1024 on the three W boards
(program region 2560 KB, ~258 KB of headroom; eight claudeusage-sized apps
still fit). The debug image grew ~190 KB in the twelve days between the two
overflows, so the next one is a matter of weeks unless the W debug profile
gives something up (line numbers, as thumbv6m already does, are ~27 KB).

2026-10-14: done — line numbers are off by default on every board, −71,544 B
on this image (65,644 B of it the SDK's tables at 294 classes; the ~27 KB
was the RP2040 at 145). With the Third round's `Utf8` pool and the October
dedup rounds first, the image is 2,128,432 B, ~481 KB under the region
(`flash-budget-2026-09.md`, 2026-10-14 amendment).

## Follow-ups (each gated by a measurement, none done here)

- **Native-path name decode** (3.3 % of a graphics workload's CPU): a native
  target decodes `(class, name, descriptor)` on every call because the
  handler API takes `&str`. Remembering the three `&'static` slices per site
  would put pointers into the pointer-free resolution tables (they survive an
  app reload only because they hold none); a handler API keyed by the
  `Methodref`'s pack-time hashes would be the clean fix and is the natural
  successor to this work. `from_utf8` alone is 1 %: the builder already
  refuses a name that is not UTF-8, so the check is redundant on a validated
  image — kept, because a corrupted image would then be undefined behaviour
  rather than `InvalidBytecode`.
- ~~**`alloc_with_defaults` chain walk**~~ — done in the second round,
  from the packer instead of a memo: see below.
- **Tag nibble packing** in the link table (−8 KB of SDK flash) and dropping
  the header words the RP2040 never reads, if the RP2040 gets tight again
  (215 KB free in the 1152K region today).
- **`checkcast` / `instanceof` / catch by class-entry hash** (tag-7 hash
  descriptors, ~7 KB SDK flash): `is_instance_of` already walks by hash, but
  the CP class name is still decoded first.
- **`ObjectHeap::class_table` keyed by class index** instead of a
  `&'static str` scan, and the `Vec<ClassFile>` replaced by the two static
  segments (−4 KB RAM on the RP2350).
- ~~**`papk-info --verify`**~~ — `papk-info` runs `validate_structure`,
  which includes the deep check, on every file it opens.

## Results

### Per step — benchmark, device, release + `--shrink --shrink-app`, plain (ms)

| section | step 0 | step 1 | step 3 | step 4 | step 5 | step 6 |
|---|---|---|---|---|---|---|
| method_dispatch | 11564 | 11481 | 11618 | 11868 | **8277** | 8279 |
| interface_dispatch | 7564 | 7561 | 8502 | 8101 | **5711** | 5707 |
| builtin_dispatch | 20989 | **7138** | 7344 | 7386 | 7447 | 7156 |
| native_static_dispatch | 2594 | 2521 | 2735 | 2538 | 2408 | 2532 |
| object_allocation | 7746 | **6379** | **12246** | **6034** | **4862** | 4655 |
| string_operations | 7613 | **4410** | **7131** | **3999** | 3891 | 3958 |
| TOTAL | 123619 | **105415** | 113716 | 104585 | 97264 | 96955 |

Step 1 (negative caching): a class-file-less call went from ~70 µs to ~24 µs;
`object_allocation` moved because every `Object.<init>` was one of those
walks; the unrelated sections sit within ±1 %, the rebuild noise floor.

Step 3 (link tables, `Parsed` gone) *regressed* `object_allocation` and
`string_operations` by ~1.9× and ~1.6×: `find_class` was still a linear
scan, and with the parsed record gone its per-class name check read the
name hash from the flash-resident table, on every `new` and every miss.
Step 4 is the cure — the name hash back in the 16 B `ClassFile`, the
sorted class index (two binary searches instead of a ~250-class scan), and
superclass/interface walks by the tables' hashes: both sections end below
their step 1 figures, and the sim's deterministic `pending-op drain` span
(1,803 insns, 122 resolutions) spends 0 µs resolving where step 3 spent
20 µs and the baseline 1 µs. `interface_dispatch` and `builtin_dispatch`
sit +3…7 % over step 1 on this image; both are warm-cache sections that
resolution no longer touches, so that is layout noise until the plain
median says otherwise (the `parity-metrics` build's counters are
unchanged between steps 3 and 4).

Step 5 (descriptor-first hit path): a resolved Java call no longer touches
the constant pool at all — the `Methodref`'s pack-time record gives the
argument count, the receiver's class id keys the probe, and the frame is
built straight from the caller's operand stack. `method_dispatch` and
`interface_dispatch` drop 30 %, `object_allocation` 19 % (every `<init>`
is such a call); the native sections are flat, as expected — a native
target still decodes the names for the handlers' string API.

Step 6a (claim hint): flat on this benchmark, whose natives are all
claimed at depth 0; what it removes is the per-call superclass re-walk on
natives inherited by app classes (`MyActivity extends Activity`, a custom
`View`, an exception subclass), pinned by the recorder test rather than
measured here.

Device figures: testbench_rp2350 firmware, release, on the bench's RP2350 slot.
"plain" is the build without `parity-metrics` — the real-world number; the
`parity-metrics` build (what `parity-bench.sh --hil` records) is ~1.7× slower
and is kept for its deterministic counters. Device wall-clock across rebuilds
carries ±5 % layout noise, so each figure is the median of same-image runs and
the deterministic counters travel with it.

### Speed — benchmark, release + `--shrink --shrink-app`, plain (ms)

| section | before (89405ab1) | after | Δ |
|---|---|---|---|
| method_dispatch (200k virtual calls) | 11,564 | 8,279 | -28.4 % |
| interface_dispatch (200k interface calls) | 7,564 | 5,707 | -24.6 % |
| builtin_dispatch (300k class-file-less virtual calls) | 20,989 | 7,156 | -65.9 % |
| native_static_dispatch (100k framework static natives) | 2,594 | 2,532 | -2.4 % |
| object_allocation | 7,746 | 4,655 | -39.9 % |
| string_operations | 7,613 | 3,958 | -48.0 % |
| array_operations | 22,116 | 22,082 | -0.2 % |
| control_flow | 6,302 | 6,210 | -1.5 % |
| int / long / float / double arithmetic (sum) | 37,125 | 36,370 | -2.0 % |
| **TOTAL** | **123,619** | **96,955** | **-21.6 %** |

Per call before: builtin ≈ 70 µs; native static ≈ 26 µs; method_dispatch
iteration ≈ 58 µs. After: builtin ≈ 24 µs; method_dispatch iteration ≈ 41 µs
(the iteration is ~10 bytecodes plus the call; the call itself lost about
17 µs). Sections resolution never touched — the arithmetic, arrays, control
flow — sit within ±1 %, which is this image's noise floor; the "after"
column is one image, and the deterministic-counter build below moves the
same way.

### Speed — benchmark, parity-metrics build (deterministic counters)

| | before | after |
|---|---|---|
| device shrink: wall / method / interface / builtin / native_static / object_alloc / string_ops (ms) | 214,443 / 18,234 / 12,419 / 25,165 / 4,374 / 9,317 / 8,390 | 184,905 / 14,165 / 10,134 / 10,867 / 4,374 / 6,899 / 5,190 (3 runs, p2p 0.000 %) — wall −13.8 % |
| device no-shrink: wall / method / interface / builtin / native_static / object_alloc / string_ops (ms) | 232,086 / 19,957 / 13,577 / 29,839 / 4,836 / 11,694 / 9,890 | 188,629 / 15,125 / 10,770 / 12,570 / 4,579 / 6,768 / 4,974 — wall −18.7 % |
| sim pico_display2_w shrink: wall / method / interface / builtin / native_static / object_alloc / string_ops (ms, median of 3) | 4,511 / 490 / 243 / 305 / 87 / 258 / 153 | 4,278 / 440 / 221 / 199 / 85 / 227 / 122 — wall −5.2 % (the host has no XIP flash to save) |
| insns / allocs / gcs (device) | 69,365,716 / 100,290 / 418 | 69,365,715 / 100,289 / 417 (steps 3–6; one alloc-failure retry fewer, see below) |

The counters are deterministic for a given image *and heap*: an allocation
that finds the heap full is retried after a collection (`retry_after_gc`),
and each retry counts one instruction, one allocation and one GC. They
therefore move with heap headroom, not only with the interpreter — the sim
reproduces the device's 715 / 289 / 417 exactly under a 330 KB limit, and
gives 651 / 225 / 391 under 480 KB. The −1 / −1 / −1 since step 3 is one
retry fewer, bought by the ~76 KB of parsed metadata the step freed; the
gate for "the interpreter executes the same program" is the counters at a
fixed heap, which hold.

### Where the CPU goes after step 6a — graphicsbench, pico_display2_w, release + shrink + shrink-app

DWT `PCSR` samples of core 0 over the bench's 12 s run (30,070 busy samples of
44,905; the sampler and its recipe are in the sram-hotpath design, Appendix B;
attribution by `nm -S` on the flashed ELF). Shares of busy time:

| group | share | what is in it |
|---|---|---|
| LVGL (C) | 48.7 % | `get_prop_core` 12.0, `lv_event_send` 7.3, `get_selector_style_prop` 5.4, blend 3.1, style lookups, fonts |
| interpreter loop | 2.5 % | `Executor::run` |
| constant-pool name decode | 3.3 % | `from_utf8` 1.0, `cp_name_and_type` 0.6, `cp_member_ref` 0.6, `cp_class_name` 0.5 — the names a *native* target still decodes for the handlers' string API, plus `ldc`/`new` class names |
| framework handler walk + memo | 1.9 % | `dispatch_module` 0.9, `PicodroidNativeHandler::dispatch` 0.6, `BuiltinHandler::dispatch` 0.5 |
| `op_invoke` | 0.8 % | the whole descriptor-first path |
| `finalize_native` / `dispatch_native` | 0.8 % | |
| graphics module dispatch | 0.4 % | `graphics::dispatch_with`, `is_view`, the per-class method matches |
| resolve cache | 0.4 % | |
| `name_eq` / `bcmp` | 0.3 % | |
| `find_class` / index | 0.2 % | |
| frame push/pop, GC | 0.2 %, 0.2 % | |

Everything the plan's step 6b would have touched — the graphics class `match`,
`is_view`/`is_view_group`, the string compares — is under half a percent of
the CPU on the workload it was meant for; the rendering it feeds is a
hundred times that. 6b is dropped. The one interpreter-side item left with a
visible share is the native path's name decode (3.3 %): a `&str` API on the
handler side needs the names, and caching them per site would put pointers
into the pointer-free resolution tables. Noted as a follow-up, not done.

### Memory — claudeusage History page

| | before | after | Δ |
|---|---|---|---|
| sim census: classes parsed / parsedB (host) / devB~ (device model) / class table | 113 of 280 / 76,768 / 75,864 / 5,612 | 280 registered, nothing parsed / 0 / 0 / 4,492 (16 B a class; 3,372 at step 3's 12 B) | −75,864 −1,120 |
| sim snapshot: live (obj / arr / str), nused, nfree, largest block | 17,012 (12,068 / 4,312 / 632), 266,200, 151,592, 108,048 | 17,060 (12,116 / 4,312 / 632), 185,112, 232,680, 215,736 | arena in use **−81,088**; largest free block ×2 |
| device `pdb sysmon`, boot page: free heap / min free / JVM live / post-GC floor / largest free | 115,824 / 111,376 / 21,347 / 11,934 / 99,136 | 168,192 / 158,632 / 21,299 / 11,934 / 139,776 | free heap **+52,368**, min free +47,256, largest free +40,640; JVM live ±0 |
| device `pdb sysmon`, after 3 × key B: free heap / min free / JVM live | 117,456 / 111,376 / 18,913 | 169,912 / 158,632 / 18,865 | free heap **+52,456** |

### Flash and static RAM (size lane, helloworld, release)

| | before | after | Δ |
|---|---|---|---|
| rp2040 flash / ram | 905,156 / 246,692 (896K region) | did not link in the 896K region (overflow ~40 KB); `app_region_kb` 1024 → 768 gives 1152K: 959,660 (step 3), 962,436 (step 4), 964,092 (step 5), 964,704 / 246,684 (step 6a) | +59,548 flash, RAM −8 |
| rp2350 flash / ram | 1,355,624 / 414,336 | 1,476,920 (step 3); 1,478,636 (step 4); 1,479,996 (step 5); 1,480,560 / 414,336 (step 6a) | +124,936 flash, RAM ±0 |
| benchmark.papk / claudeusage.papk (shrink + shrink-app) | 5,368 B / ~99 KB | 6,992 B / 118,004 B | +30 % / +19 %: the link tables and the index |
| framework class section in firmware (rp2350 `testbench_rp2350`, 246 classes) | — (raw class files) | 103,056 B of tables + ~4 KB directory and index over the class bytes | the flash the RAM came from |

(The committed ratchet was 903,824 / 1,354,080; the tree measured +1.3 / +1.5 KB
above it before this work began.)

## Second round (2026-09-30): what else the packer can take over

The first round stored offsets and hashes and resolved nothing. This round
asked which of the remaining run-time work is fixed at pack time, measured
each candidate first, and built the ones the numbers supported.

### Measurement first

Counters under `parity-metrics` (`packtime:` line, printed with every span
report and at exit): `ldc` executions and how many produced a `String`,
`invokedynamic`, `checkcast` + `instanceof`, `new`, each with its time, and
the flash-resident strings `intern` had to copy to the heap. Boot and launch
print how long the package scan, each system app's validation, class
registration and the asset registry took.

`pico_touch_kit` (RP2350B), release + `--shrink --shrink-app`,
`parity-metrics` build (each timed op carries about 1–2 µs of clock reads):

| per operation, before | qa_ui | langsuite_kt_stdlib |
|---|---|---|
| `ldc` (77 % / 96 % of them strings) | 19.1 µs | 33.6 µs |
| `new` | 36.4 µs | 46.6 µs |
| `checkcast` / `instanceof` | 17 µs (63 of them) | 19.4 µs (2,975 of them) |
| `invokedynamic` | 196 µs (67) | 139 µs (17) |
| average bytecode, for scale | ≈ 1.5 µs | |

At boot, with two system apps and one installed app: system-app validation
1.8 ms (launcher, 10 KB) + 9.0 ms (settings, 37 KB); the region scan 27 ms
for a 97 KB app and 36 ms for a 163 KB one — about 0.25 ms per KB of PAPK,
nearly all of it the deep link-table check. Registering ~280 classes takes
1.3–1.6 ms and the asset registry 0.1–0.2 ms.

What that ruled in and out:

- A string `ldc` cost 13–22 average bytecodes: a linear byte-compare against
  every interned string, inside a scheduler-atomic section, and — once the
  app had built its first dynamic string — a heap copy of every literal not
  seen before (705 copies, 8.8 KB, in the Kotlin suite). **Built.**
- `new` cost 24–31 average bytecodes. **Built.**
- Type checks cost as much per operation but only a Kotlin-heavy workload
  runs many (11 % of the Kotlin suite's time, under 0.1 % of qa_ui).
  **Not built here** — see "Left for a decision".
- `invokedynamic` is slow but rare: 13 ms of a 2 s run (0.6 %). Not built.
- Class registration and the asset registry are not worth touching.

### What was built

**A literal pool per class section.** The section builder deduplicates every
`String` constant of the set into a pool after the index; each class's
`StringDesc` carries its row. The runtime gives the top of the `u16`
string-reference range to the two pools — the framework's, then the app's,
ending at `0xFFFF` — so an `ldc` of a string is `pool base + row`: no entry
in `StringTable`, no search, no atomic section, no copy
(`StringTable::set_literal_pools`, `literal_ref`; `helpers::resolve_ldc`).
The table's own entries still start at 0 and may not grow into the pools.
A literal's `hashCode()` is read from its row. A constant the framework and
the app both spell has a row in each pool, so `if_acmpeq` / `if_acmpne`
treat two literal references with equal bytes as one object
(`StringTable::same_literal`, JLS §3.10.5). The collector never marks or
sweeps a literal. A class linked outside a section (tests, `link-at-load`)
carries `LIT_NONE` and interns as before.

**Instance layouts.** Each `FieldInfo` now records the field's slot among
its class's own fields and its kind (reference, int-like, float, long,
double); the header records how many slots the class's own fields take and
where its superclass sits in the section. `new` on a site the resolution
tables know (`ObjectHeap::alloc_instance`) walks the chain by index — the
only lookup left is the step from an app class to its framework parent —
sums the slot counts, and writes typed zeros for the primitive fields in one
pass. It decodes no class name, no superclass name and no descriptor, and
allocates no `Vec` for the chain. `op_new` probes its site before reading
the constant pool, and `ObjectHeap::intern_class` looks a name up by pointer
before comparing bytes. `helpers::super_index` — every method and field
walk — uses the same index.

**System apps are not deep-checked at boot.** A system app is part of the
firmware image, and the build script refuses to embed one that fails
`validate_structure`. `packages::register_system` now runs
`papk_format::validate_embedded` on a device: the header, the manifest walk
and the class section's bounds. The simulator, which takes its system apps
from files at run time, still checks them in full.

### Results

Same board and build as above.

| | before | after | Δ |
|---|---|---|---|
| qa_ui: `ldc`, total / each | 94.1 ms / 19.1 µs | 21.2 ms / 4.3 µs | −77 % |
| qa_ui: `new`, total / each | 136.9 ms / 36.4 µs | 68.8 ms / 18.3 µs | −50 % |
| qa_ui: allocations / collections | 13,774 / 78 | 13,347 / 74 | −427 / −4 |
| langsuite_kt_stdlib: `ldc`, total / each | 71.7 ms / 33.6 µs | 11.0 ms / 5.2 µs | −85 % |
| langsuite_kt_stdlib: `new`, total / each | 49.8 ms / 46.6 µs | 34.1 ms / 31.9 µs | −32 % |
| langsuite_kt_stdlib: allocations / collections | 5,095 / 19 | 4,390 / 17 | −705 / −2 |
| literals copied to the heap (either app) | 402 / 705 | 0 | |
| boot: system-app validation (launcher + settings) | 10.8 ms | 0.05 ms | −10.7 ms |
| boot: region scan, 163 KB → 175 KB Kotlin app | 35.6 ms | 48.2 ms | **+12.6 ms** |
| bytecodes executed | | unchanged | |

The whole-run effect on a UI workload is small, as the first round's profile
predicted: qa_ui's 2 s handler span went 1,971 → 1,946 ms, which is inside
its run-to-run spread, because 45 % of it is inside native calls (LVGL).
The interpreter columns are where it shows.

Costs:

| | before | after | Δ |
|---|---|---|---|
| rp2350 flash (`testbench_rp2350`) | 1,480,020 | 1,487,932 | +7,912 |
| rp2040 flash (`testbench_rp2040`) | 965,724 | 970,564 | +4,840 (208.8 KB free) |
| static RAM, both | | | ±0 |
| qa_ui.papk / langsuite_kt_stdlib.papk | 44,612 / 162,944 | 50,336 / 175,096 | +12.8 % / +7.5 % |
| framework pool | — | 383 rows for 438 `String` entries | |

An app grows by 12 B per distinct string constant, 4 B per `String` entry,
2 B per field and 8 B per class. The boot scan of an installed app got
slower with it (the pool and the superclass indices are validated too),
which more than cancels the system-app saving for a large string-heavy app.

### Left for a decision

- **Type checks** — recorded in the backlog,
  [quality-roadmap.md](../quality-roadmap.md) ("A type-check cache"), with
  the measurement and both designs.
- **`invokedynamic`**: a per-site record (target, capture count, parameter
  kinds) and one cached proxy for a non-capturing lambda. 0.6 % today.
- **Resource strings** (`getString`) still copy to the heap on every call;
  a third flash-backed reference range would serve them as the pools serve
  literals. Only apps with `res/` string tables benefit.
- **`ConstantValue` is never read.** A `static final` compile-time constant
  has no `putstatic` in `<clinit>`; javac and kotlinc inline such constants
  at every use, so no `getstatic` of one has been seen, but a class from
  another compiler that reads one would see the type's default.

### Installed apps are deep-checked once (2026-09-30)

The boot scan was the device's integrity gate and ran the deep check on
every installed app at every boot — ~0.28 ms per KB, 48 ms for one 175 KB
app, growing with everything installed. Decided: check once, keep a receipt.

The boot-meta sector gains a third page, the **verified page** (`"PDBV"` at
offset 512; `papk_format::flash_image`). A scan that finds it reads only the
run's bounds (`validate_embedded`); a scan that does not runs
`validate_structure` as before and lists the run as unverified.
`packages::mark_verified` then writes the page for every unverified run that
passed. It is called where the check has just happened with the JVM parked:
by the installer right after the rescan that ends an install
(`PackageDirectory::mark_verified`), and by the boot path after `cleanup`.
The build script writes the page for the image it bakes, which it has just
validated. No page is programmed twice; an erase of the run takes the
receipt with it; a relocation copies the image sectors only, so the moved
run is checked again by the next scan and marked again.

What this trades away: a flash fault in an image *after* its receipt was
written is no longer caught by the scan. The class tables are read on trust,
as the framework's always were. Section CRCs or a signature (app-store
roadmap S3) are where that protection would come back, at a far lower cost
per byte than the deep check.

`pico_touch_kit`, same build as above, 175 KB Kotlin app baked, then a 60 KB
and a 1 KB app installed over pdb:

| scan | before | after |
|---|---|---|
| boot, one 175 KB app | 48.2 ms | 1.7 ms |
| boot, 175 KB + 60 KB apps | ≈ 62 ms (not measured; 48.2 + 14.2) | 1.7 ms |
| the rescan that ends an install of the 60 KB app | checks every app | 14.2 ms: the new run only, then its receipt |
| the rescan that ends an install of a 1 KB app | checks every app | 2.4 ms |
| after an uninstall | checks every app | 1.8 ms |

The 1.7 ms that remains is the header walk of the 9.9 MB region's 2,496
sectors.

## Third round (2026-10-13): one Utf8 pool per section

The section kept every class file whole, so the set's `Utf8` constants were
repeated in nearly every class: on the RP2040's unshrunk framework section
(186 classes, 261,296 B) `java/lang/Object` appeared 145 times, `Code` 142,
`<init>` 140, `()V` 137 — 87,946 B of `Utf8` payload in 5,044 entries, of
which 2,343 distinct strings were 46,946 B. Every runtime read of a `Utf8`
already went through four `Linked` accessors (`utf8`, `name`, `super_name`,
`interface_name`), so the bytes could move without the interpreter noticing.

**Format (link layout 3, PAPK v3).** The section gains a pool, its last
region: every distinct `Utf8` of the set once, in order of first appearance,
as `[u16 BE len][bytes]` padded to 4, entry 0 the empty string. A class keeps
each `Utf8` entry's tag byte alone (the length goes too: the class bytes
stop being a standard class file, and `walk_cp` takes a `Utf8Form`). Every
word that held a `Utf8` data offset — a `Utf8`'s constant-pool word,
`name_off`/`super_off` (now `name_ref`/`super_ref`), `IfaceInfo.utf8_off` —
holds a **ref**, the entry's pool offset over 4: a `u16` reaches 256 KB of
pool, and the largest pool built today (the host's unshrunk corpus with line
numbers) is 105,948 B. Ref 0 is the empty string, which no class may be
named, so `super_ref == 0` still means "no superclass". Literal rows point
into the pool instead of into the first class that spelled the string.

**Finding the pool from a thin pointer.** A registered `ClassFile` keeps the
table's address and nothing else (16 B on the device). Rather than a third
pointer per class (+4 B RAM × ~300 classes), the table's header carries the
pool's place: `pool_rel` (w23–24, bytes from the table to the pool) and
`pool_words` (w25), which `Link::from_raw` turns back into the pool slice.
They are section words like `super_idx`: the builder patches them, and
`ClassSection::class` refuses a table whose pool words do not name the
section's pool (`BadPool`), so every class the JVM registers came through
that check. `Link` now carries `{ words, pool }`; `Linked` is unchanged.

**What validation proves.** `Link::validate` walks the pooled class, checks
each `Utf8` ref names an entry, and re-derives every other word reading the
`Utf8`s through those refs — names are hashed and UTF-8-checked from the
same bytes the runtime will read. `ClassSection::validate` adds that the
pool's entries tile it with zero padding. A `Utf8` ref is the class's
content, as its bytes were: corrupt one and the class names other bytes,
which the hashes then disagree with wherever the table depends on them.

**One format, so no section-less tables.** `link_class` now links a class as
a section of its own; `ClassFile::parse` (tests, `link-at-load`) leaks that
section 4-aligned. `build::unpooled_class` is the inverse — the class file
back from a pooled class — used by `papk-pack --repack` and by the corpus
test that rebuilds the whole embedded section from its own classes and
requires the same bytes (`framework_section_relinks_byte_for_byte`). The
corpus tests that re-parsed `class_bytes()` now take `class_files()`.

### Results

The framework section, release, measured on the built `framework_clss.bin`:

| board, mode | before | after | change |
|---|---|---|---|
| testbench_rp2040, no-shrink | 261,296 B | 219,256 B | −42,040 B (−16.1 %) |
| testbench_rp2040, shrink | 197,648 B | 181,608 B | −16,040 B (−8.1 %) |
| testbench_rp2350, no-shrink | 561,804 B | 460,796 B | −101,008 B (−18.0 %) |

Firmware, size lane (`parity-bench.sh --size-only`, release helloworld):
testbench_rp2040 1,042,044 → 1,002,504 B of program flash against
`ratchet.toml`, testbench_rp2350 1,587,808 → 1,475,636 B; static RAM
unchanged on both. The ratchet figures were taken elsewhere (a build path
of a different length moves the panic strings by kilobytes), so the
like-for-like number is the RP2040 against 3b654785 built here the same
way: 1,044,916 → 1,002,504 B, −42,412 B, of which the section is −42,040 B
and code −424 B per symbol — no code growth from the pool's indirection.
The shrunk RP2040 image, the same way: −16,436 B per symbol.
App sections, unshrunk, against the v2 size of the same classes:
claudeusage −26,268 B (−18.8 %), injectdemo −7,012 B (−25.1 %),
collectionsdemo −516 B, calculator −136 B; a one-class app grows by the
16-byte section header, entry 0 and padding (helloworld +52 B).

On the bench (`hil-run.sh`, both shrink modes): every helloworld row on
testbench_rp2040 and on the RP2350 W slot (pico_enviro_mon_w) — on-device
`pdb install` with its deep check, the reject rows, and on the W slot the
multi-app rows (list, uninstall, no-room, compact) over the baked launcher
and settings — plus benchmark, qa_lang, qa_oop and (RP2350) langsuite: all
PASS. Benchmark TOTAL against that morning's nightly at 3b654785: W slot
−1.3 % (no-shrink) and −2.6 % (shrink), every section within ±7 %;
testbench_rp2040 −1.1 % and +2.3 %, where the large per-section swings are
in sections that never read a `Utf8` (double arithmetic +41 %, control flow
−17 %, shrink) — the RP2040's code-placement noise — while the sections on
the changed path are flat or faster (native static dispatch, which decodes
the names on every call, −7.7 % / −7.6 %; builtin dispatch −4.0 % / −3.3 %).

Not done here: an app section sharing the framework's pool (apps are
already tied to one framework build by `framework-map-version`); the
unused second framework blob `platforms/rp/build.rs` builds; the unshrunk
framework path skipping papk-pack's modified-UTF-8 normalisation.

## Fourth round (2026-12-28): no class files

Layout 3 still kept a class file beside every table, minus its `Utf8` bytes, and the table
pointed into it. `quality-roadmap.md` had measured what that cost as the framing alone: 26 B a
method and the tag bytes and payloads of the constant pool, 105–115 KB on `testbench_rp2350`. It
was done now because 1.0 freezes the package format: afterwards it breaks installed apps or needs
a second reader.

**Format (link layout 4, PAPK v4).** A class is its table and a **body**: per method
`max_stack`, `max_locals`, `code_len`, the bytecode and, when flagged, its exception and line
tables; then the values of the numeric and dynamic constants; then the bootstrap entries.
`crates/class-link/src/layout.rs` has the words. What made it smaller than the estimate:

- **Every name is a ref.** Fields, methods and member references name their class, name and
  descriptor by pool ref, so no `Utf8` or `NameAndType` entry is left, nor the `Class` entries only
  a member reference used. A resolve miss reads three refs where it followed five entries.
- **The constant pool is what the code names.** The linker keeps the entries an instruction, an
  exception table or a bootstrap entry names, renumbers them in class-file order and rewrites the
  operands. An index only falls, so an `ldc`'s byte still holds it and no instruction changes
  length.
- **Attributes that are not read are not there**: field flags, `ConstantValue`, `Exceptions`, the
  attribute names themselves.

**Validation reads the class, not its source.** Until now the validator derived the table again
from the class file beside it. There is none, so `Linked::validate` holds the parts to each other:
every ref names a UTF-8 pool entry; every hash, slot, kind and argument count is what the name or
descriptor beside it derives to; descriptors belong to one entry each, in order; every range lies
in the body. Two checks are new: an instruction's constant-pool operand must name an entry of a
kind it can use, and an exception table must stay inside its method. Both were run-time
`InvalidBytecode` before, and are pack-time and install-time refusals now.

**The way back.** `build::unlinked` writes a class file that links to the same bytes: that is what
`papk-pack --repack` relinks, what the corpus test pins over the whole framework, and what the
`link_class` fuzz target asserts for anything that links. It is not the file the class came from.

### Results

The framework section, release, no shrink, no line numbers, same tree before and after:

| board | layout 3 | layout 4 | change |
|---|---|---|---|
| testbench_rp2350 (327 classes) | 552,692 B | 364,284 B | −188,408 B (−34.1 %) |
| testbench_rp2040 (214 classes) | 296,528 B | 196,240 B | −100,288 B (−33.8 %) |

With line numbers, unshrunk, the host's section went 631,108 → 419,668 B (−33.5 %). Of that:
bytecode 87,307 B, exception and line tables 46,580, preambles and constants 24,628, tables
122,882 (376 B a class), the name pool 125,856; the rest is the index, the literals and padding.
Firmware, size lane (release helloworld) against the ratchet of c506380c, the SDK changes of the
same round included: testbench_rp2350 1,601,472 → 1,408,856 B, testbench_rp2040 1,113,748 →
1,018,560 B; static RAM unchanged. PAPKs shrink alike: the golden `minimal.papk` 604 → 420 B.

On the bench, benchmark TOTAL (shrink) on testbench_rp2040 is 281,603 ms at 2f100e4a against
305,259 to 305,264 ms on the three nights before at bf261db5 (−7.8 %). The LVGL bump and the SDK
changes are between the two trees and code placement moves this board by a few percent on its own,
so that is not all the format's; the RP2350 was not timed.
