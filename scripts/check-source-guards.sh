#!/usr/bin/env bash
# Source-tree invariants that are pure text checks: no compiler, seconds long.
# Shared by scripts/pre-commit (its `twins` and `cfg_gates` stages) and the CI
# `guards` job, so a bypassed hook (--no-verify, a merge) still meets them on
# the server.
#
#   ./scripts/check-source-guards.sh                  # every check
#   ./scripts/check-source-guards.sh --twins          # shadow twins only
#   ./scripts/check-source-guards.sh --cfg-gates      # cfg-gate hygiene only
#   ./scripts/check-source-guards.sh --unsafe         # unsafe ratchet only
#   ./scripts/check-source-guards.sh --unsafe-accept  # rewrite its baseline
#   ./scripts/check-source-guards.sh --panics         # panic ratchet only
#   ./scripts/check-source-guards.sh --panics-accept  # rewrite its baseline
#   ./scripts/check-source-guards.sh --layers         # crate layering only
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"

check_twins() {
  # The extraction moved ~26k LOC out of platforms/rp/src. A move that leaves a
  # same-named file behind compiles fine and then silently diverges: commit
  # fc896b3 is the precedent, and ESP's removed scaffold accumulated 17 such
  # twins before anyone noticed. So: no relative path may exist under both
  # trees, except the ones below.
  #
  # The exceptions are two ends of one seam, not copies:
  #   gc_root_registration.rs — one provider list per crate is the design
  #                             (docs/designs/shared-core-extraction.md §3.G)
  #   hal/mod.rs              — core's is the trait/facade surface, the
  #                             family's is the rp-vs-sim routing
  #   pdb/mod.rs              — core's is the wire protocol, the family's wires
  #                             its four impls into it. Same shape as hal/mod.rs:
  #                             one name, two ends of a seam.
  #   fs/mod.rs               — core's is LittleFS itself (behind the `littlefs`
  #                             feature); the family's picks the backing store
  #                             and re-exports. Same shape again.
  #
  # hal/sim/mod.rs was a third exception until the simulator's last three stubs
  # moved to core; the family's copy is gone, so the pair is gone with it.
  local twin_allow='^(gc_root_registration\.rs|hal/mod\.rs|pdb/mod\.rs|fs/mod\.rs)$'
  local twins
  twins=$({ comm -12 \
      <(cd "$REPO_ROOT/platforms/rp/src" && find . -name '*.rs' | sed 's|^\./||' | sort) \
      <(cd "$REPO_ROOT/crates/picodroid-core/src" && find . -name '*.rs' | sed 's|^\./||' | sort) \
    | grep -Ev "$twin_allow" || true; })
  [[ -z "$twins" ]] && return 0
  echo ""
  echo "ERROR: these paths exist under BOTH platforms/rp/src and"
  echo "       crates/picodroid-core/src:"
  echo "$twins" | sed 's/^/         /'
  echo ""
  echo "       A file left behind by a move is a shadow twin: both copies"
  echo "       compile, one is dead, and they drift apart silently. Delete"
  echo "       the stale one. If the pair is genuinely two ends of a seam,"
  echo "       add it to twin_allow in scripts/check-source-guards.sh with a"
  echo "       comment saying why."
  return 1
}

check_cfg_gates() {
  # docs/parity-audit.md BLD-02/X2: sim builds keep `family-rp` ACTIVE (the
  # board feature chain), so a gate written as not(feature = "family-rp") does
  # NOT mean "not the simulator" — it selects the no-family path. The
  # existing occurrences are deliberate cross-family gates; a new one usually
  # wants `feature = "sim"` spelled out instead.
  #
  # Was 4 before the shared-core extraction, now 0. Each of the four picked
  # between a real platform capability and a stub — FreeRTOS mutexes vs no-ops
  # (monitor_store x2), a debug-bridge stop poll vs `false` (lvgl/calibration,
  # then native_handler's `interrupted`). Every one of those is a question the
  # RTOS and platform-hook seams now answer, so the gates were deleted rather
  # than moved.
  #
  # The expected count is 0 because that is the end state, not a coincidence:
  # a new occurrence is shared code guessing at the platform instead of asking
  # it. If one is genuinely right, raise the count here and record it under
  # BLD-02 in docs/parity-audit.md.
  # `|| true` because the expected count is now 0: grep exits 1 when it matches
  # nothing, and under `set -euo pipefail` that would abort on the very state
  # this check is supposed to accept.
  # Every workspace crate, not only picodroid-core: code lifted out of core
  # into a crate of its own (pd-drivers, pd-install, ...) is still shared code.
  local gates
  gates=$({ grep -rn --include='*.rs' 'not(feature = "family-rp")' \
    "$REPO_ROOT/platforms/rp/src" "$REPO_ROOT/crates" || true; } | wc -l | tr -d ' ')
  [[ "$gates" == "0" ]] && return 0
  grep -rn --include='*.rs' 'not(feature = "family-rp")' \
    "$REPO_ROOT/platforms/rp/src" "$REPO_ROOT/crates" || true
  echo ""
  echo "ERROR: expected 0 'not(feature = \"family-rp\")' cfg gates,"
  echo "       found $gates. Sim builds activate family-rp, so this"
  echo "       pattern does not exclude the simulator. Prefer a HAL/RTOS/host"
  echo "       seam method, or spell the gate feature = \"sim\". If the new"
  echo "       gate is genuinely correct, bump the expected count in"
  echo "       scripts/check-source-guards.sh and note it under BLD-02 in"
  echo "       docs/parity-audit.md."
  return 1
}

UNSAFE_BASELINE="$REPO_ROOT/scripts/unsafe-baseline.conf"

# One line per workspace crate: `<crate dir> <blocks> <fns> <impls>
# <static mut> <undocumented>`. Text counts over non-comment lines, so they
# move with the code and with nothing else:
#   blocks        `unsafe {`
#   fns           `unsafe fn`, `unsafe extern "C" fn`
#   impls         `unsafe impl`
#   static mut    `static mut` declarations (not `&'static mut T`)
#   undocumented  `unsafe {` with no SAFETY on its line, the three above, or
#                 the comment run (attributes included) above its statement --
#                 the text shadow of clippy::undocumented_unsafe_blocks,
#                 which picodroid-core and platforms/rp deny
unsafe_counts() {
  local dir
  for dir in "$REPO_ROOT"/crates/*/ "$REPO_ROOT"/platforms/*/ "$REPO_ROOT"/tools/*/; do
    [[ -f "$dir/Cargo.toml" ]] || continue
    dir="${dir%/}"
    find "$dir" -name target -prune -o -name '*.rs' -print0 | sort -z \
      | xargs -0 awk -v crate="${dir#"$REPO_ROOT"/}" '
          FNR == 1 { a = b = c = run = "" }
          {
            line = $0
            if (line !~ /^[[:space:]]*\/\//) {
              # Code only: an ABI string is a token, any other string
              # literal is text (a test fixture naming `unsafe impl`).
              gsub(/extern[[:space:]]+"[A-Za-z]+"/, "extern_abi", line)
              gsub(/"([^"\\]|\\.)*"/, "\"\"", line)
              n = gsub(/unsafe[[:space:]]*\{/, "&", line)
              blocks += n
              if (n > 0 && (a b c run $0) !~ /SAFETY/) undoc += n
              fns += gsub(/unsafe[[:space:]]+(extern_abi[[:space:]]+)?fn[[:space:]]/, "&", line)
              impls += gsub(/unsafe[[:space:]]+impl[ <]/, "&", line)
              # Not the `&'"'"'static mut T` of a return type.
              smut += gsub(/(^|[^'"'"'])static[[:space:]]+mut[[:space:]]/, "&", line)
            }
            a = b; b = c; c = $0
            # The comment run above the statement the next line belongs to:
            # comment and attribute lines extend it, a line that ends a
            # statement or opens or closes a block ends it, and the middle
            # lines of a statement split over several lines keep it.
            if ($0 ~ /^[[:space:]]*(\/\/|#\[)/) run = run $0
            else if ($0 ~ /[;{},][[:space:]]*$/ || $0 ~ /^[[:space:]]*$/) run = ""
          }
          END { printf "%s %d %d %d %d %d\n", crate, blocks, fns, impls, smut, undoc }'
  done
}

check_unsafe() {
  # The count of `unsafe` only goes down (docs/designs/unsafe-reduction-2026-09.md).
  # A rise fails; so does a fall the baseline has not caught up with, the way
  # the binary-size ratchet does, so the floor is always the tree's own.
  local current
  current=$(unsafe_counts)
  if [[ "${1:-}" == "accept" ]]; then
    {
      echo "# Per-crate counts of unsafe Rust; scripts/check-source-guards.sh --unsafe."
      echo "# crate blocks fns impls static_mut undocumented"
      echo "$current"
    } > "$UNSAFE_BASELINE"
    echo "wrote ${UNSAFE_BASELINE#"$REPO_ROOT"/}"
    return 0
  fi
  [[ -f "$UNSAFE_BASELINE" ]] || { echo "ERROR: $UNSAFE_BASELINE is missing"; return 1; }
  local report
  report=$(awk -v names="blocks fns impls static_mut undocumented" '
      BEGIN { split(names, name, " ") }
      NR == FNR { if ($0 !~ /^#/ && NF == 6) { base[$1] = $0 }; next }
      {
        seen[$1] = 1
        if (!($1 in base)) { printf "new   %s: not in the baseline\n", $1; next }
        split(base[$1], was, " ")
        for (i = 2; i <= 6; i++) {
          if ($i > was[i]) printf "rise  %s: %s %d -> %d\n", $1, name[i - 1], was[i], $i
          if ($i < was[i]) printf "fall  %s: %s %d -> %d\n", $1, name[i - 1], was[i], $i
        }
      }
      END { for (k in base) if (!(k in seen)) printf "gone  %s: still in the baseline\n", k }
    ' "$UNSAFE_BASELINE" <(echo "$current"))
  [[ -z "$report" ]] && return 0
  echo ""
  echo "$report" | sort | sed 's/^/         /'
  echo ""
  if echo "$report" | grep -q '^rise'; then
    echo "ERROR: more unsafe Rust than scripts/unsafe-baseline.conf allows."
    echo "       Reach for a shared primitive first (picodroid-core's util/,"
    echo "       a HAL or RTOS seam method). If the new unsafe is genuinely"
    echo "       needed, give it a SAFETY comment and raise the baseline in"
    echo "       the same commit: ./scripts/check-source-guards.sh --unsafe-accept"
  else
    echo "ERROR: scripts/unsafe-baseline.conf is behind the tree. Lower it in"
    echo "       the same commit: ./scripts/check-source-guards.sh --unsafe-accept"
  fi
  return 1
}

PANIC_BASELINE="$REPO_ROOT/scripts/panic-baseline.conf"

# One line per firmware crate: `<crate dir> <unwrap> <expect> <panic>
# <unreachable> <todo> <unimplemented>`. Text counts over non-test,
# non-comment code, string literals blanked: a file is read up to its first
# `#[cfg(test)]` / `#[test]`, `tests/` directories, `build.rs` and
# `test_*.rs` / `*_test(s).rs` files are skipped. Host-side crates
# (build_support, test_support, fuzz-targets, tools/) are not counted: a
# panic there fails a build or a test, not a board. The crates at zero carry
# `#![deny(clippy::unwrap_used, ...)]` as well (clippy.toml allows them in
# tests); the ratchet is for the crates still on their way down. The vendored
# TLS client is counted too: it parses what a hostile server sends, and three
# of its panics were reachable from there until 2026-12-27. Its `unwrap!`
# macro counts as an unwrap.
panic_counts() {
  local dir
  for dir in "$REPO_ROOT"/crates/*/ "$REPO_ROOT"/platforms/*/ "$REPO_ROOT"/third_party/embedded-tls/; do
    [[ -f "$dir/Cargo.toml" ]] || continue
    dir="${dir%/}"
    case "${dir#"$REPO_ROOT"/}" in
      crates/fuzz-targets|crates/test_support|crates/build_support) continue ;;
    esac
    find "$dir" -name target -prune -o -name '*.rs' -print0 \
      | grep -zv '/tests/' | grep -zv '/build\.rs$' \
      | grep -zvE '/(test_[^/]*|[^/]*_tests?)\.rs$' | sort -z \
      | xargs -0 awk -v crate="${dir#"$REPO_ROOT"/}" '
          FNR == 1 { cut = 0 }
          cut { next }
          /^[[:space:]]*#\[cfg\(test\)\]/ || /^[[:space:]]*#\[cfg\(any\(test/ || /^[[:space:]]*#\[test\]/ { cut = 1; next }
          {
            line = $0
            if (line ~ /^[[:space:]]*\/\//) next
            gsub(/"([^"\\]|\\.)*"/, "\"\"", line)
            u += gsub(/\.unwrap\(\)/, "&", line)
            u += gsub(/(^|[^_a-zA-Z])unwrap!\(/, "&", line)
            e += gsub(/\.expect\(/, "&", line)
            p += gsub(/(^|[^_a-zA-Z])panic!/, "&", line)
            r += gsub(/(^|[^_a-zA-Z])unreachable!/, "&", line)
            t += gsub(/(^|[^_a-zA-Z])todo!/, "&", line)
            i += gsub(/(^|[^_a-zA-Z])unimplemented!/, "&", line)
          }
          END { printf "%s %d %d %d %d %d %d\n", crate, u, e, p, r, t, i }'
  done
}

check_panics() {
  # Firmware never panics on purpose: a panic on a board is a reset with the
  # app's state gone. The count only goes down, the way the unsafe ratchet
  # works: a rise fails, and so does a fall the baseline has not recorded.
  local current
  current=$(panic_counts)
  if [[ "${1:-}" == "accept" ]]; then
    {
      echo "# Per-crate counts of panic sites in non-test firmware code; scripts/check-source-guards.sh --panics."
      echo "# crate unwrap expect panic unreachable todo unimplemented"
      echo "$current"
    } > "$PANIC_BASELINE"
    echo "wrote ${PANIC_BASELINE#"$REPO_ROOT"/}"
    return 0
  fi
  [[ -f "$PANIC_BASELINE" ]] || { echo "ERROR: $PANIC_BASELINE is missing"; return 1; }
  local report
  report=$(awk -v names="unwrap expect panic unreachable todo unimplemented" '
      BEGIN { split(names, name, " ") }
      NR == FNR { if ($0 !~ /^#/ && NF == 7) { base[$1] = $0 }; next }
      {
        seen[$1] = 1
        if (!($1 in base)) { printf "new   %s: not in the baseline\n", $1; next }
        split(base[$1], was, " ")
        for (i = 2; i <= 7; i++) {
          if ($i > was[i]) printf "rise  %s: %s %d -> %d\n", $1, name[i - 1], was[i], $i
          if ($i < was[i]) printf "fall  %s: %s %d -> %d\n", $1, name[i - 1], was[i], $i
        }
      }
      END { for (k in base) if (!(k in seen)) printf "gone  %s: still in the baseline\n", k }
    ' "$PANIC_BASELINE" <(echo "$current"))
  [[ -z "$report" ]] && return 0
  echo ""
  echo "$report" | sort | sed 's/^/         /'
  echo ""
  if echo "$report" | grep -q '^rise'; then
    echo "ERROR: more panic sites than scripts/panic-baseline.conf allows."
    echo "       Firmware returns an error it can act on; it does not panic"
    echo "       (CLAUDE.md, golden rules). Return the crate's error type and"
    echo "       propagate with ?, or unwrap_or* a fallback that is truly"
    echo "       correct. A provably infallible site may stay, with a comment"
    echo "       saying why, and the baseline raised in the same commit:"
    echo "       ./scripts/check-source-guards.sh --panics-accept"
  else
    echo "ERROR: scripts/panic-baseline.conf is behind the tree. Lower it in"
    echo "       the same commit: ./scripts/check-source-guards.sh --panics-accept"
  fi
  return 1
}

check_layers() {
  # A crate depends only on lower layers (scripts/layers.conf; the map is in
  # CLAUDE.md). cargo metadata --no-deps reads the manifests and nothing else.
  python3 "$REPO_ROOT/scripts/check-layers.py"
}

case "${1:-}" in
  --twins)         check_twins ;;
  --cfg-gates)     check_cfg_gates ;;
  --unsafe)        check_unsafe ;;
  --unsafe-accept) check_unsafe accept ;;
  --panics)        check_panics ;;
  --panics-accept) check_panics accept ;;
  --layers)        check_layers ;;
  "")
    rc=0
    check_twins || rc=1
    check_cfg_gates || rc=1
    check_unsafe || rc=1
    check_panics || rc=1
    check_layers || rc=1
    exit "$rc"
    ;;
  *) echo "Usage: $(basename "$0") [--twins|--cfg-gates|--unsafe|--unsafe-accept|--panics|--panics-accept|--layers]" >&2; exit 2 ;;
esac
