//! Backing store for `SPG_TEST_FIXED_CLOCK_MICROS` (test-mode GUC).
//! Only ever written when that GUC is set; production engines never touch it.

pub(crate) static FIXED_CLOCK_MICROS: core::sync::atomic::AtomicI64 =
    core::sync::atomic::AtomicI64::new(0);

pub(crate) fn fixed_clock_from_env() -> i64 {
    FIXED_CLOCK_MICROS.load(core::sync::atomic::Ordering::Relaxed)
}
