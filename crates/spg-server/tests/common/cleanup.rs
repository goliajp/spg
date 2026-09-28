//! What a test process leaves behind: scratch directories, and servers a
//! failed test never killed.

use std::process::Child;
use std::sync::{Mutex, Once};
use std::time::{Duration, SystemTime};

/// v7.38.19 — the base every test scratch directory hangs off.
///
/// 161 files across this workspace build a unique path under
/// `std::env::temp_dir().join("spg-tests")` per run and none of them removes it. On the
/// machine this was found on, `$TMPDIR` had reached **61,708 entries and
/// 30 GB** — and it was not only disk. `spg-server` swept that directory
/// at every start, so one `readdir` took **95 seconds** and every server
/// an e2e test spawned waited a minute and a half before it could
/// listen. The failures that produces read exactly like a busy machine:
/// `EWOULDBLOCK` on a socket read, "server didn't publish native listen
/// addr within Ns".
///
/// The server no longer scans `$TMPDIR` (its run files moved into
/// `spg-run/`), so what is left is the mess itself. Putting every test's
/// scratch under one directory does not stop the tests leaking — that
/// needs 161 edits with a guard type, and the common shape here is a
/// helper that CREATES the directory and returns a path INSIDE it, so a
/// drop guard would delete it before the caller could use it. So the
/// first call in each test process removes what is older than any run:
/// left alone, a testbed running the suite all day filled its 32 GB
/// `/tmp` in three days and the next run failed with `No space left on
/// device`.
#[must_use]
pub fn tmp_base() -> std::path::PathBuf {
    static SWEPT: Once = Once::new();
    let p = std::env::temp_dir().join("spg-tests");
    let _ = std::fs::create_dir_all(&p);
    SWEPT.call_once(|| remove_older_than(&p, Duration::from_secs(6 * 3600)));
    p
}

fn remove_older_than(base: &std::path::Path, age: Duration) {
    let Some(cutoff) = SystemTime::now().checked_sub(age) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < cutoff)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Servers this process started. A test that fails before its own kill
/// leaves its server running after the process ends — a testbed had six
/// of them still alive three days on — so whatever is still ours when
/// the process exits is killed then.
static SPAWNED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn kill_at_exit(child: &Child) {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        // SAFETY: registers a plain `extern "C"` function that captures
        // nothing; `atexit` only stores the pointer.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::atexit(kill_what_is_left) };
        assert_eq!(rc, 0, "atexit");
    });
    SPAWNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(child.id());
}

extern "C" fn kill_what_is_left() {
    let me = std::process::id().to_string();
    let pids = std::mem::take(
        &mut *SPAWNED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    for pid in pids {
        let Ok(raw) = i32::try_from(pid) else {
            continue;
        };
        // SAFETY: signal 0 only asks whether the pid exists.
        #[allow(unsafe_code)]
        let alive = unsafe { libc::kill(raw, 0) } == 0;
        // A server the test already reaped gave its pid back, and another
        // process may hold it now: only a child of this process is killed.
        if alive && parent_of(pid).as_deref() == Some(me.as_str()) {
            // SAFETY: SIGKILL to a pid just confirmed to be our child.
            #[allow(unsafe_code)]
            unsafe {
                libc::kill(raw, libc::SIGKILL);
            }
        }
    }
}

fn parent_of(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
