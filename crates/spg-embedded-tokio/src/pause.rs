//! Test-only pause points inside `AsyncDatabase::open_path`, so a test
//! can stop one caller at a chosen step, run another caller to
//! completion, and then let the first one go on. A gate fires once, for
//! one path, and only when a test armed it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::Semaphore;

/// after the live-handle check, before the in-flight lookup
pub(crate) const BEFORE_LOOKUP: &str = "before-lookup";
/// after the shared open result arrived, before anything is done with it
pub(crate) const AFTER_RESULT: &str = "after-result";

#[derive(Debug)]
pub(crate) struct Gate {
    arrived: Semaphore,
    release: Semaphore,
}

impl Gate {
    /// waits until a caller has stopped at the gate
    pub(crate) async fn arrived(&self) {
        self.arrived.acquire().await.expect("gate open").forget();
    }

    /// lets the stopped caller go on
    pub(crate) fn release(&self) {
        self.release.add_permits(1);
    }
}

type Gates = Mutex<HashMap<(PathBuf, &'static str), Arc<Gate>>>;

fn gates() -> &'static Gates {
    static GATES: OnceLock<Gates> = OnceLock::new();
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// arms a gate for the next caller that reaches `point` on `path`
/// (canonical, as `open_path` keys it)
pub(crate) fn arm(path: &Path, point: &'static str) -> Arc<Gate> {
    let gate = Arc::new(Gate {
        arrived: Semaphore::new(0),
        release: Semaphore::new(0),
    });
    gates()
        .lock()
        .unwrap()
        .insert((path.to_path_buf(), point), Arc::clone(&gate));
    gate
}

pub(crate) async fn at(path: &Path, point: &'static str) {
    let gate = gates().lock().unwrap().remove(&(path.to_path_buf(), point));
    if let Some(gate) = gate {
        gate.arrived.add_permits(1);
        gate.release.acquire().await.expect("gate open").forget();
    }
}
