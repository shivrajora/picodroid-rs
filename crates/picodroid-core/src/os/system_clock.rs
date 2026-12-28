// SPDX-License-Identifier: GPL-3.0-only
use pico_jvm::types::{JvmError, Value};

use crate::hal::system_clock as platform;

/// `SystemClock.sleep` — blocks the calling Java thread.
///
/// Returns immediately once a debug bridge has asked the JVM to stop, so a
/// `Thread.sleep(10_000)` cannot hold an install waiting ten seconds for a
/// safepoint.
///
/// The check lives here rather than in each family's `HalClock::sleep`. It
/// was the RP HAL's, which meant the simulator did not do it — a real
/// `Thread.sleep` interruptibility divergence — and meant every future family
/// had to know to repeat it, with nothing in the trait, the contract or the
/// porting guide saying so. Shared code asking `stop_requested()` is the same
/// question asked once.
pub fn sleep(args: &[Value]) -> Result<Option<Value>, JvmError> {
    let Some(Value::Long(n)) = args.first() else {
        return Err(JvmError::InvalidReference);
    };
    let Some(ms) = sleep_millis(*n) else {
        return Ok(None);
    };
    if crate::host::stop_requested() {
        return Ok(None);
    }
    platform::sleep(ms);
    Ok(None)
}

/// The platform sleep to issue for `SystemClock.sleep(ms)`, or `None` for a
/// sleep that must return immediately. Android returns at once for a zero or
/// negative argument; a plain `as u32` turned `sleep(-1)` into 49.7 days.
fn sleep_millis(ms: i64) -> Option<u32> {
    // Past 49 days, 49 days: the seam counts in a `u32`.
    (ms > 0).then(|| u32::try_from(ms).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::sleep_millis;

    #[test]
    fn negative_and_zero_sleeps_return_immediately() {
        assert_eq!(sleep_millis(-1), None);
        assert_eq!(sleep_millis(i64::MIN), None);
        assert_eq!(sleep_millis(0), None);
        assert_eq!(sleep_millis(5), Some(5));
        assert_eq!(sleep_millis(i32::MAX as i64), Some(i32::MAX as u32));
        assert_eq!(sleep_millis(i64::MAX), Some(u32::MAX));
    }
}

pub fn elapsed_realtime_nanos() -> Result<Option<Value>, JvmError> {
    let nanos = platform::elapsed_realtime_nanos();
    Ok(Some(Value::Long(nanos)))
}

// ── Wall clock ───────────────────────────────────────────────────────────
//
// `System.currentTimeMillis()` counts from boot until something calls
// `SystemClock.setCurrentTimeMillis(epochMs)` (e.g. an SNTP sync); the
// anchor stored here is `epoch_ms − elapsed_ms` at set time, so reads stay
// driven by the monotonic clock and only the origin shifts.
//
// The 64-bit offset is kept in a store/load-only seqlock (two AtomicU32
// halves + a version word): thumbv6m/thumbv8m have no 64-bit atomics, and
// thumbv6m has no CAS at all. Writers are serialised by the `AtomicSection`
// below, which suspends the scheduler across the three stores: two writers
// (the platform time task re-anchoring while an app or Settings sets the
// clock by hand) cannot interleave their halves, and the later one simply
// wins. Readers retry while the seq is odd or moving.
//
// The writer runs its three stores inside an `AtomicSection`. Without it a
// task preempted between the odd and the even store (a higher-priority
// core-0 task: touch, fs, pdb, the timer service) could hand the core to
// the UI task, whose reader below then spins on the odd seq forever: time
// slicing is off, so an equal-priority spinner never yields back to the
// writer (docs/scheduling-audit-2026-09.md, F4). With the scheduler
// suspended across the stores no context switch can land between them.

use core::sync::atomic::{AtomicU32, Ordering};

use pico_jvm::atomic_section::AtomicSection;

static WALL_SEQ: AtomicU32 = AtomicU32::new(0);
static WALL_HI: AtomicU32 = AtomicU32::new(0);
static WALL_LO: AtomicU32 = AtomicU32::new(0);

/// Current wall-clock offset in ms (0 until a sync has happened).
pub fn wall_offset_ms() -> i64 {
    loop {
        let s1 = WALL_SEQ.load(Ordering::Acquire);
        if s1 & 1 != 0 {
            continue; // write in progress
        }
        let hi = WALL_HI.load(Ordering::Acquire);
        let lo = WALL_LO.load(Ordering::Acquire);
        if WALL_SEQ.load(Ordering::Acquire) == s1 {
            return (((hi as u64) << 32) | lo as u64) as i64;
        }
    }
}

/// `SystemClock.setCurrentTimeMillis(long)` — anchors the wall clock.
/// Returns `true` (Android's return signals permission, which doesn't
/// apply here).
pub fn set_current_time_millis(args: &[Value]) -> Result<Option<Value>, JvmError> {
    let millis = match args.first() {
        Some(Value::Long(n)) => *n,
        _ => return Err(JvmError::InvalidReference),
    };
    anchor_wall_clock(millis, Anchor::Set);
    Ok(Some(Value::Int(1)))
}

/// Who is anchoring, which decides whether apps hear `ACTION_TIME_CHANGED`
/// (`broadcasts`): Android broadcasts every `setCurrentTimeMillis`, and its
/// network time service only calls that when the clock is off by more than
/// a threshold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    /// A user or an app set the clock: always a broadcast.
    Set,
    /// The time service re-anchored: a broadcast only when the clock moved
    /// by [`crate::broadcasts::TIME_SET_STEP_MS`] or more.
    Sync,
}

/// Anchor the wall clock so that `System.currentTimeMillis()` reads
/// `millis` now. Callers: the platform time task (`time_service::task`),
/// `SystemClock.setCurrentTimeMillis` from Java, and the simulator's boot
/// (`PICODROID_SIM_WALL_CLOCK`), which runs before any task exists.
pub fn anchor_wall_clock(millis: i64, anchor: Anchor) {
    let elapsed_ms = platform::elapsed_realtime_nanos() / 1_000_000;
    let offset = (millis - elapsed_ms) as u64;
    // Nothing below blocks, which is the section's one rule. The old offset
    // is read inside it too, so the step is measured against the anchor
    // this write replaces and the generation bump cannot interleave with
    // another writer's.
    let _atomic = AtomicSection::enter();
    let before =
        ((WALL_HI.load(Ordering::Relaxed) as u64) << 32) | WALL_LO.load(Ordering::Relaxed) as u64;
    let seq = WALL_SEQ.load(Ordering::Relaxed);
    WALL_SEQ.store(seq.wrapping_add(1), Ordering::Release); // odd: write begins
    WALL_HI.store((offset >> 32) as u32, Ordering::Release);
    WALL_LO.store(offset as u32, Ordering::Release);
    WALL_SEQ.store(seq.wrapping_add(2), Ordering::Release); // even: write done
    let moved_ms = (offset as i64).wrapping_sub(before as i64).saturating_abs();
    if anchor == Anchor::Set || moved_ms >= crate::broadcasts::TIME_SET_STEP_MS {
        crate::broadcasts::note_time_set();
    }
}
