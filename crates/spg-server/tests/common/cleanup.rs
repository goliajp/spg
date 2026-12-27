//! What a test process leaves behind: scratch directories, and servers a
//! failed test never killed.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, SystemTime};

/// The directory every test scratch directory of this process hangs off:
/// `spg-tests/run-<pid>` under the system temp dir, removed when the
/// process exits. The helpers that make scratch directories return a path
/// inside a directory they create, so a per-test drop guard would delete
/// it under the caller; one directory per process is removed at exit
/// instead. A process killed before exit leaves its directory, so the
/// first call also removes anything older than any run.
#[must_use]
pub fn tmp_base() -> std::path::PathBuf {
    RUN_DIR
        .get_or_init(|| {
            let base = std::env::temp_dir().join("spg-tests");
            let _ = std::fs::create_dir_all(&base);
            remove_older_than(&base, Duration::from_secs(6 * 3600));
            let run = base.join(format!("run-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&run);
            // SAFETY: registers a plain `extern "C"` function that captures
            // nothing; `atexit` only stores the pointer.
            #[allow(unsafe_code)]
            let rc = unsafe { libc::atexit(remove_run_dir) };
            assert_eq!(rc, 0, "atexit");
            run
        })
        .clone()
}

static RUN_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

extern "C" fn remove_run_dir() {
    if let Some(dir) = RUN_DIR.get() {
        let _ = std::fs::remove_dir_all(dir);
    }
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
    if let Some(watch) = WATCH.get() {
        watch.record(child.id());
    }
}

/// `atexit` does not run in a process that a signal ends. After this call a
/// shell waits for this process to be gone, in a process group of its own,
/// and ends each server started since whose pid still has the start time it
/// was written down with.
pub fn end_servers_if_broken_off() {
    let _ = WATCH.get_or_init(Watch::start);
}

static WATCH: OnceLock<Watch> = OnceLock::new();

struct Watch {
    servers: Mutex<std::fs::File>,
    /// Its standard input ends when this process is gone.
    _shell: Child,
}

/// `$1` holds a line `<pid> <start time>` for each server.
const END_WHAT_IS_LEFT: &str = r#"cat > /dev/null
while read -r pid since; do
  [ "$pid" -gt 1 ] && kill -0 "$pid" 2> /dev/null || continue
  now=$(echo $(ps -o lstart= -p "$pid"))
  [ "$now" = "$since" ] && kill -9 "$pid"
done < "$1"
rm -f "${1:?}""#;

impl Watch {
    fn start() -> Self {
        let servers = std::env::temp_dir().join("spg-tests");
        std::fs::create_dir_all(&servers).unwrap();
        let servers = servers.join(format!("servers-{}", std::process::id()));
        let file = std::fs::File::create(&servers).unwrap();
        let shell = Command::new("sh")
            .args(["-c", END_WHAT_IS_LEFT, "sh"])
            .arg(&servers)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        Self {
            servers: Mutex::new(file),
            _shell: shell,
        }
    }

    fn record(&self, pid: u32) {
        let out = Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let since = String::from_utf8_lossy(&out.stdout);
        let since = since.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut file = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        writeln!(file, "{pid} {since}").unwrap();
    }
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
