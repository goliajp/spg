//! The single-file WAL upgrade, interrupted by a real SIGKILL instead of
//! an in-process panic: a child process (this test binary, re-run on one
//! ignored test) opens an old-layout database and parks at a step of the
//! upgrade; the parent kills it there, then reopens the database without
//! clearing the dead child's lock and expects every committed row.

use crate::e2e_single_file_wal_upgrade_crash_920::{
    count, make_single_file_layout, scratch, wal_path,
};
use spg_embedded::Database;
use spg_engine::testkit::injection::{InjectionStore, enter_scope, parse_action};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ENV_DB: &str = "WAL_UPGRADE_KILL_CHILD_DB";
const ENV_POINT: &str = "WAL_UPGRADE_KILL_CHILD_POINT";
const ENV_READY: &str = "WAL_UPGRADE_KILL_CHILD_READY";
const CHILD_TEST: &str = "e2e_single_file_wal_upgrade_kill9_920::child_parks_in_upgrade";
/// Child point value meaning: finish the open, then wait to be killed.
const AFTER_OPEN: &str = "after_open";

fn staging(db: &Path) -> PathBuf {
    let mut s = wal_path(db).into_os_string();
    s.push(".upgrading");
    PathBuf::from(s)
}

fn touch(p: &str) {
    std::fs::write(p, b"").unwrap();
}

fn park_forever() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Runs only as the child of `kill_at`.
#[test]
#[ignore = "child process of the SIGKILL upgrade tests"]
fn child_parks_in_upgrade() {
    let (Ok(db), Ok(point), Ok(ready)) = (
        std::env::var(ENV_DB),
        std::env::var(ENV_POINT),
        std::env::var(ENV_READY),
    ) else {
        return;
    };
    if point == AFTER_OPEN {
        let _h = Database::open_path(Path::new(&db)).unwrap();
        touch(&ready);
        park_forever();
    }
    let store = Arc::new(InjectionStore::default());
    store.attach(point.clone(), parse_action("wait").unwrap());
    let watcher = Arc::clone(&store);
    std::thread::spawn(move || {
        while watcher.parked(&point) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        touch(&ready);
    });
    let _scope = enter_scope(&store);
    let r = Database::open_path(Path::new(&db));
    panic!("the open returned without parking: {:?}", r.map(|_| ()));
}

/// Start the child on `db`, wait until it is parked at `point`, SIGKILL it.
fn kill_at(db: &Path, point: &str) {
    let ready = db.with_extension("child-ready");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([CHILD_TEST, "--exact", "--ignored", "--test-threads=1"])
        .env(ENV_DB, db)
        .env(ENV_POINT, point)
        .env(ENV_READY, &ready)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited before reaching {point}: {status}");
        }
        assert!(
            Instant::now() < deadline,
            "child did not reach {point} in 120 s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // std's Child::kill is SIGKILL on unix
    child.kill().unwrap();
    let status = child.wait().unwrap();
    assert!(
        !status.success(),
        "child at {point} was not killed: {status}"
    );
}

/// What the disk must hold when the kill lands at `point`, so a test
/// that silently killed at another step cannot pass. Whether the old file
/// is still there before the staging directory is complete is left to the
/// row count to judge.
fn assert_layout_at_kill(db: &Path, point: &str) {
    let wal = wal_path(db);
    let stg = staging(db);
    match point {
        "legacy_wal_upgrade_staging_created" => {
            assert_eq!(std::fs::read_dir(&stg).unwrap().count(), 0);
        }
        "legacy_wal_upgrade_staged" => {
            assert_ne!(std::fs::read_dir(&stg).unwrap().count(), 0);
        }
        "legacy_wal_upgrade_old_removed" => {
            assert!(!wal.exists(), "old file still there at {point}");
            assert_ne!(std::fs::read_dir(&stg).unwrap().count(), 0);
        }
        AFTER_OPEN => {
            assert!(wal.is_dir());
            assert!(!stg.exists());
        }
        other => panic!("no layout known for {other}"),
    }
}

fn reopen_after_kill_at(label: &str, point: &str) {
    let dir = scratch(label);
    let db = dir.path().join("app.db");
    make_single_file_layout(&db);
    kill_at(&db, point);
    assert_layout_at_kill(&db, point);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(count(&mut h), 8, "rows lost after SIGKILL at {point}");
    assert!(wal_path(&db).is_dir(), "upgrade unfinished after {point}");
    assert!(!staging(&db).exists(), "staging left after {point}");
    h.execute("INSERT INTO t VALUES (8, 8)").unwrap();
    drop(h);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(count(&mut h), 9, "second reopen after SIGKILL at {point}");
}

#[test]
fn sigkill_with_staging_empty_keeps_every_commit() {
    reopen_after_kill_at("k9-created", "legacy_wal_upgrade_staging_created");
}

#[test]
fn sigkill_with_both_layouts_present_keeps_every_commit() {
    reopen_after_kill_at("k9-staged", "legacy_wal_upgrade_staged");
}

#[test]
fn sigkill_after_old_file_removed_keeps_every_commit() {
    reopen_after_kill_at("k9-removed", "legacy_wal_upgrade_old_removed");
}

#[test]
fn sigkill_after_upgraded_open_keeps_every_commit() {
    reopen_after_kill_at("k9-opened", AFTER_OPEN);
}
