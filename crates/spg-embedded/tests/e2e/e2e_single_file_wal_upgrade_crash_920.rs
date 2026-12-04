//! A database whose WAL is still one file (the layout before the chunk
//! directory) is upgraded on its first open. Commits that only that file
//! holds must survive a crash at any step of the upgrade.

use spg_embedded::{Database, Value};
use spg_engine::testkit::injection::{Action, InjectionStore, enter_scope};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) fn scratch(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("spg-wal-upgrade-{label}-"))
        .tempdir()
        .unwrap()
}

pub(crate) fn wal_path(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(".wal");
    PathBuf::from(s)
}

pub(crate) fn count(db: &mut Database) -> i64 {
    match &db.query("SELECT count(*) FROM t").unwrap()[0][0] {
        Value::BigInt(n) => *n,
        other => panic!("count(*) gave {other:?}"),
    }
}

/// Leave `db` as an old release left it: a snapshot holding 3 rows and a
/// single WAL file holding 5 more rows committed after that snapshot.
pub(crate) fn make_single_file_layout(db: &Path) {
    let mut h = Database::open_path(db).unwrap();
    h.execute("CREATE TABLE t (id INT NOT NULL PRIMARY KEY, n INT)")
        .unwrap();
    for i in 0..3 {
        h.execute(&format!("INSERT INTO t VALUES ({i}, {i})"))
            .unwrap();
    }
    h.checkpoint().unwrap();
    for i in 3..8 {
        h.execute(&format!("INSERT INTO t VALUES ({i}, {i})"))
            .unwrap();
    }
    assert_eq!(count(&mut h), 8);
    h.simulate_crash();
    Database::force_unlock(db).unwrap();

    let wal = wal_path(db);
    let mut chunks: Vec<PathBuf> = std::fs::read_dir(&wal)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wal"))
        .collect();
    chunks.sort();
    assert_ne!(chunks.len(), 0);
    let mut bytes = Vec::new();
    for c in &chunks {
        bytes.extend(std::fs::read(c).unwrap());
    }
    std::fs::remove_dir_all(&wal).unwrap();
    std::fs::write(&wal, &bytes).unwrap();
    assert!(wal.is_file());
}

/// Open `db` with a crash injected at `point`; the open must stop there.
fn open_crashing_at(db: &Path, point: &str) {
    let store = Arc::new(InjectionStore::default());
    store.attach(point, Action::Error(format!("crash at {point}")));
    let guard = enter_scope(&store);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Database::open_path(db).map(Database::simulate_crash)
    }));
    drop(guard);
    match r {
        Err(_) => {}
        Ok(r) => panic!("open_path did not reach {point}: {r:?}"),
    }
    Database::force_unlock(db).unwrap();
}

fn reopen_after_crash_at(label: &str, point: &str) {
    let dir = scratch(label);
    let db = dir.path().join("app.db");
    make_single_file_layout(&db);
    open_crashing_at(&db, point);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(count(&mut h), 8, "rows lost after a crash at {point}");
    assert!(wal_path(&db).is_dir());
    drop(h);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(count(&mut h), 8, "second reopen after a crash at {point}");
}

#[test]
fn crash_after_old_file_removed_keeps_its_commits() {
    reopen_after_crash_at("removed", "legacy_wal_upgrade_old_removed");
}

#[test]
fn crash_with_both_layouts_present_applies_commits_once() {
    reopen_after_crash_at("staged", "legacy_wal_upgrade_staged");
}

#[test]
fn upgrade_without_crash_keeps_every_commit() {
    let dir = scratch("clean");
    let db = dir.path().join("app.db");
    make_single_file_layout(&db);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(count(&mut h), 8);
    assert!(wal_path(&db).is_dir());
}
