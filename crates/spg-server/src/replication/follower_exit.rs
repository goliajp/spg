//! What a test can ask of a follower at a named point, the n-th time it gets
//! there. Test-only.
//!
//! * `SPG_CHAOS_FOLLOWER_EXIT_AT=<place>:<n>` ends the process with nothing
//!   flushed or unwound: a crash at that point.
//! * `SPG_CHAOS_FOLLOWER_FAIL_AT=<place>:<n>` returns an error there.
//! * `SPG_CHAOS_FOLLOWER_HOLD_AT=<place>:<n>:<file>` creates `<file>.reached`
//!   and waits there while `<file>` exists.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// the primary's snapshot is the database file, the old log still here
    Snapshot,
    /// the log holds the preamble alone, the position is still the old one
    Reset,
    /// the engine holds the snapshot, the position is still the old one
    Installed,
    /// a frame of the log is received, nothing is done with it
    Frame,
    /// a frame's records are in the log, not synced
    Synced,
    /// a frame's records are in the log, none of them applied
    Logged,
    /// one record of a frame is applied
    Record,
    /// a whole frame is applied, the position in front of it
    Applied,
    /// a checkpoint has the new log, without the primary's sessions yet
    NewFile,
}

/// One of the three variables, and how often its place was reached.
struct Knob {
    name: &'static str,
    asked: OnceLock<Option<(Place, u64, String)>>,
    seen: AtomicU64,
}

impl Knob {
    const fn new(name: &'static str) -> Self {
        Self {
            name,
            asked: OnceLock::new(),
            seen: AtomicU64::new(0),
        }
    }

    fn read(&self) -> Option<(Place, u64, String)> {
        let asked = std::env::var(self.name).ok()?;
        let mut parts = asked.splitn(3, ':');
        let place = match parts.next()? {
            "snapshot" => Place::Snapshot,
            "reset" => Place::Reset,
            "installed" => Place::Installed,
            "frame" => Place::Frame,
            "synced" => Place::Synced,
            "logged" => Place::Logged,
            "record" => Place::Record,
            "applied" => Place::Applied,
            "newfile" => Place::NewFile,
            _ => return None,
        };
        let n = parts.next()?.parse().ok()?;
        Some((place, n, parts.next().unwrap_or_default().to_string()))
    }

    /// What follows the count, when this is the time asked for.
    fn hit(&self, place: Place) -> Option<&str> {
        let (at, n, rest) = self.asked.get_or_init(|| self.read()).as_ref()?;
        (*at == place && self.seen.fetch_add(1, Ordering::Relaxed) + 1 == *n).then_some(rest)
    }
}

static EXIT: Knob = Knob::new("SPG_CHAOS_FOLLOWER_EXIT_AT");
static FAIL: Knob = Knob::new("SPG_CHAOS_FOLLOWER_FAIL_AT");
static HOLD: Knob = Knob::new("SPG_CHAOS_FOLLOWER_HOLD_AT");

pub(super) fn reached(place: Place) -> std::io::Result<()> {
    if let Some(file) = HOLD.hit(place) {
        std::fs::write(format!("{file}.reached"), b"")?;
        while std::path::Path::new(file).exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if EXIT.hit(place).is_some() {
        eprintln!("spg-server: chaos — exiting inside the follower's stream");
        std::process::exit(86);
    }
    if FAIL.hit(place).is_some() {
        return Err(std::io::Error::other(
            "chaos: injected failure inside the follower's stream",
        ));
    }
    Ok(())
}
