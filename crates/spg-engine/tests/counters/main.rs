//! Tests that read the engine's process-global counters, which exist only
//! under `--features perf-counters` (the gate runs this target that way;
//! a plain build says so and asserts nothing).
//!
//! A test counting passes or locators reads a counter twice and asserts
//! on the difference, so another test running at the same time would
//! bump it in between and the reading would be the apparatus, not the
//! code. Each of these was once its own target for that reason, which
//! cost a link of the whole engine per test in every build. They share a
//! process now, and each holds [`one_at_a_time`] for its whole body.

mod builtin_call_920;
mod composite_eq_probe_903;
mod depend_body_reads_920;
mod drop_body_reads_920;
mod mysql_regexp_compiled_920;
mod nested_calls_920;
mod per_row_parse_920;
mod pred_int_lane_counters;
mod prepared_fold_920;
mod range_scan_920;
mod rebase_keeps_index_904;
mod uniq_collated_probe_903;
mod uniq_composite_probe;
mod uniq_prune_counters;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Whether to assert. Off: this build does not count, say so and skip.
/// On: the test's probe must have moved its counter — a probe that no
/// longer reaches the path its test names read as "feature off" for as
/// long as the test decided that from the probe, and asserted nothing.
pub(crate) fn counting(label: &str, moved: bool) -> bool {
    if !spg_engine::PERF_COUNTERS {
        eprintln!(
            "{label}: perf-counters is OFF, nothing asserted \
             (the gate runner passes --features perf-counters)"
        );
        return false;
    }
    assert!(
        moved,
        "{label}: perf-counters is ON and the probe did not move its counter; \
         the probe no longer reaches the path this test names"
    );
    true
}

/// Held for a test's whole body: no other test in this process touches
/// the counters meanwhile.
pub(crate) fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
