//! Helpers shared by this crate's test binaries.

/// 9.2.0 — nanoseconds since the epoch, never the same twice in this
/// process. Scratch directories are named by it, and the clock alone
/// repeats: macOS reports whole microseconds, so two tests that started in
/// the same one ran on the same data files (one recovered the other's
/// rows).
#[allow(dead_code)]
#[must_use]
pub fn unique_nanos() -> u128 {
    static LAST: std::sync::Mutex<u128> = std::sync::Mutex::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is past the epoch")
        .as_nanos();
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *last = now.max(*last + 1);
    *last
}
