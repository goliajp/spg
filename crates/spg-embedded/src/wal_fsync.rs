//! The WAL's fsync chokepoint and what a failed fsync does.

use std::fs::File;

// v7.37.13 (A1.4 / A1.5) — fsync-failure policy.
//
// Default behaviour: a WAL fsync failure is a durability invariant
// violation. The honest answer is to stop the process so the
// supervisor restarts and replay re-establishes a consistent state
// from the last good WAL boundary. Continuing on a poisoned WAL
// (the pre-v7.37.13 behaviour) leaves every subsequent commit
// claiming durability it does not have.
//
// Opt-out (A1.5): `SPG_DATA_SYNC_RETRY=on` keeps the old behaviour
// (poison the WAL + surface Err on every later call). Operators
// who already have a higher-level supervisor or who specifically
// want a graceful failure path can flip this.
//
// Implementation notes:
//   * The env var is read once and cached (OnceLock). Re-export of
//     the var after process start is intentionally ignored — the
//     durability policy is a process-lifetime invariant, not a
//     runtime tunable.
//   * The `#[cfg(test)] FSYNC_RETRY_OVERRIDE` atomic lets the test
//     suite drive the policy without touching the env (which is
//     not thread-safe across parallel tests on modern stdlib).
//   * `FSYNC_FAIL_INJECT` is a one-shot test-only switch that
//     forces the next WAL `sync_data` to return EIO so the retry
//     path can be exercised without a real disk failure. Always
//     consumed via `swap(false, ...)` so one injection fires once.

/// v7.37.13 (A1.4) — true when the operator opted into the
/// pre-v7.37.13 poison-and-return-Err behaviour. False (default)
/// causes [`handle_wal_fsync_fail`] to `std::process::abort()`
/// after logging.
fn data_sync_retry_on() -> bool {
    #[cfg(test)]
    {
        let v = FSYNC_RETRY_OVERRIDE.load(std::sync::atomic::Ordering::Acquire);
        if v == 1 {
            return true;
        }
        if v == 0 {
            return false;
        }
        // v < 0 → fall through to env-based reading.
    }
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| std::env::var("SPG_DATA_SYNC_RETRY").as_deref() == Ok("on"))
}

/// v7.37.13 (A1.4) — central fsync-failure handler. Returns `Err`
/// only when the operator opted in to the legacy retry path; the
/// default aborts the process so durability invariants stay honest.
pub(crate) fn handle_wal_fsync_fail(err: std::io::Error) -> std::io::Result<()> {
    if data_sync_retry_on() {
        return Err(err);
    }
    eprintln!(
        "[spg] FATAL: WAL fsync failed: {err}. Aborting to honor durability \
         invariant. Set SPG_DATA_SYNC_RETRY=on to disable this and continue \
         on a poisoned WAL (caller will see Err on every subsequent commit)."
    );
    #[cfg(test)]
    {
        // Tests don't want the runner to die. Record the would-be
        // abort and panic so catch_unwind / assert_panics can pick
        // it up. Production callers never reach this branch (they
        // hit the abort below).
        FSYNC_PANIC_OBSERVED.store(true, std::sync::atomic::Ordering::Release);
        panic!("test-mode wal-fsync abort: {err}");
    }
    #[cfg(not(test))]
    {
        std::process::abort();
    }
}

/// v7.37.13 (A1.4) — `#[cfg(test)]` override for [`data_sync_retry_on`].
///   -1 = use env (default, production path)
///    0 = force OFF (= default policy, PANIC on fsync fail)
///    1 = force ON  (= legacy retry path)
#[cfg(test)]
pub(crate) static FSYNC_RETRY_OVERRIDE: std::sync::atomic::AtomicI8 =
    std::sync::atomic::AtomicI8::new(-1);

/// v7.37.13 (A1.4) — `#[cfg(test)]` witness: set to `true` when the
/// default (PANIC) branch fires inside a test (we panic instead of
/// abort under test cfg so the runner survives, then assert this).
#[cfg(test)]
pub(crate) static FSYNC_PANIC_OBSERVED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// v7.37.13 (A1.4) — thin alias for `File::sync_data`. Was a wrapper
/// for #[cfg(test)] global inject in earlier drafts; injection is
/// now per-WalGroup (see `WalGroup::arm_fsync_fail`) so this helper
/// is straight-through on every build. Kept as a named helper so
/// future fsync-related policies (e.g. SPG_WAL_BARRIER mode) have
/// a single chokepoint to hook.
#[inline]
pub(crate) fn wal_sync_data(f: &mut File) -> std::io::Result<()> {
    WAL_FSYNC_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    f.sync_data()
}

/// How many times the WAL has been fsynced, for tests that need to say
/// what group-commit actually promises: N concurrent writes cost far
/// fewer than N durable syncs.
///
/// Round 858 — `group_commit.rs` asserted that instead through the
/// clock, "64 inserts in under 128 ms, since serial would be ~256". A
/// wall-clock stand-in for batching answers the machine rather than the
/// engine: it fails on a busy box that batches perfectly, and passes on
/// a fast disk that batches nothing. The count does not move when the
/// machine does. Same shape as `MATVIEW_DELTA_APPLIED` next door in
/// spg-engine, and the chokepoint above was kept for exactly this.
pub static WAL_FSYNC_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
