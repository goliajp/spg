//! Named-lock deadlines survive the host retrying a MySQL statement.

extern crate std;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use core::cell::RefCell;
use core::marker::PhantomData;
use std::time::{Duration, Instant};

use crate::advisory::AdvisoryKey;

#[derive(Default)]
struct StatementWaits {
    deadlines: BTreeMap<(AdvisoryKey, i64), Option<Instant>>,
    pending: Option<PendingWait>,
}

std::thread_local! {
    static WAITS: RefCell<Option<StatementWaits>> = const { RefCell::new(None) };
}

/// A named-lock wait, with no deadline for a negative timeout.
#[derive(Debug)]
pub struct PendingWait {
    pub until: Option<Instant>,
}

/// Enables named-lock waits on a MySQL connection thread for one statement.
/// The host retries outside the engine and reuses the guard across attempts.
#[derive(Debug)]
pub struct NamedLockWaits(PhantomData<Rc<()>>);

impl NamedLockWaits {
    pub fn begin() -> Self {
        WAITS.with_borrow_mut(|waits| *waits = Some(StatementWaits::default()));
        Self(PhantomData)
    }

    /// Take the wait reported by the latest attempt.
    pub fn take_pending(&self) -> Option<PendingWait> {
        WAITS.with_borrow_mut(|waits| waits.as_mut()?.pending.take())
    }
}

impl Drop for NamedLockWaits {
    fn drop(&mut self) {
        WAITS.with_borrow_mut(|waits| *waits = None);
    }
}

pub(crate) fn expired(key: AdvisoryKey, seconds: i64) -> bool {
    WAITS.with_borrow(|waits| {
        waits
            .as_ref()
            .and_then(|w| w.deadlines.get(&(key, seconds)))
            .is_some_and(|end| end.is_some_and(|end| Instant::now() >= end))
    })
}

pub(crate) fn should_wait(key: AdvisoryKey, seconds: i64) -> bool {
    if seconds == 0 {
        return false;
    }
    WAITS.with_borrow_mut(|waits| {
        let Some(waits) = waits else { return false };
        let end = *waits.deadlines.entry((key, seconds)).or_insert_with(|| {
            u64::try_from(seconds)
                .ok()
                .and_then(|seconds| Instant::now().checked_add(Duration::from_secs(seconds)))
        });
        waits.pending = Some(PendingWait { until: end });
        true
    })
}
