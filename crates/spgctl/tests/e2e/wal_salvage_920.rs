//! 9.2.0 — `spg wal-salvage`. Open refuses a WAL with a failing record
//! and intact records after it, and names this command. The fixtures were
//! written by spg-embedded 9.1.0: rows 1 to 5 committed one by one, a
//! crash tore row 5's record (7 bytes short), then 9.1.0 reopened the
//! database, checkpointed (a snapshot holding rows 1 to 4, and a marker
//! after the torn bytes), moved to a new chunk and committed rows 6 to 8
//! before crashing again. In `wal-910-zero-hole` row 5's 81 bytes read
//! back as 80 zeros instead.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use spg_embedded::{Database, Value, parse_wal_records, sorted_wal_chunks};

fn scratch(label: &str) -> PathBuf {
    let p = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-wal-salvage-{label}-{}",
        crate::common::unique_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// A copy of fixture `name` in a scratch directory; its db path.
fn fixture(name: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let dir = scratch(name);
    let db = dir.join("db.spg");
    fs::copy(from.join("db.spg"), &db).unwrap();
    let wal = with_suffix(&db, ".wal");
    fs::create_dir_all(&wal).unwrap();
    for e in fs::read_dir(from.join("db.spg.wal")).unwrap() {
        let p = e.unwrap().path();
        fs::copy(&p, wal.join(p.file_name().unwrap())).unwrap();
    }
    db
}

fn salvage(db: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spg"))
        .args(["wal-salvage", "--db"])
        .arg(db)
        .output()
        .unwrap()
}

fn rows(db: &mut Database) -> Vec<String> {
    db.query("SELECT id, v FROM t ORDER BY id")
        .unwrap()
        .iter()
        .map(|r| match (&r[0], &r[1]) {
            (Value::Int(n), Value::Text(v)) => format!("{n}:{v}"),
            other => panic!("row {other:?}"),
        })
        .collect()
}

/// The one file `wal-salvage` saved the cut bytes of the damaged chunk to.
fn saved_file(db: &Path) -> PathBuf {
    let dir = db.parent().unwrap();
    let v: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n.starts_with("db.spg.wal.cut-") && !n.ends_with(".wal")
        })
        .collect();
    assert_eq!(v.len(), 1, "expected one saved file: {v:?}");
    v[0].clone()
}

fn assert_refused_naming_salvage(db: &Path) {
    match Database::open_path(db) {
        Ok(_) => panic!("open accepted a WAL with damage before intact records"),
        Err(e) => {
            let msg = format!("{e}");
            assert!(msg.contains("WAL corrupt"), "{msg}");
            assert!(
                msg.contains(&format!("spg wal-salvage --db {}", db.display())),
                "the error does not name the salvage command: {msg}"
            );
        }
    }
    // the process that saw the error exits; its lock goes stale
    Database::force_unlock(db).unwrap();
}

#[test]
fn torn_record_910_wrote_over_is_salvaged() {
    let db = fixture("wal-910-torn");
    let chunks = sorted_wal_chunks(&with_suffix(&db, ".wal")).unwrap();
    assert_eq!(chunks.len(), 2);
    let first = fs::read(&chunks[0]).unwrap();
    let second = fs::read(&chunks[1]).unwrap();
    // row 5's record starts where row 4's ends; its commit was never
    // acknowledged
    let row5 = 410;
    assert_eq!(first.len(), 546);
    assert_refused_naming_salvage(&db);
    // the refused open changed nothing
    assert_eq!(fs::read(&chunks[0]).unwrap(), first);

    let out = salvage(&db);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains(&format!("at byte {row5}")), "{stdout}");
    assert_eq!(fs::read(&chunks[0]).unwrap(), &first[..row5]);
    let saved = saved_file(&db);
    assert!(stdout.contains(&saved.display().to_string()), "{stdout}");
    assert_eq!(fs::read(&saved).unwrap(), &first[row5..]);
    // the later chunk left the log whole
    assert!(!chunks[1].exists());
    let moved = with_suffix(
        &saved,
        &format!(".{}", chunks[1].file_name().unwrap().display()),
    );
    assert_eq!(fs::read(&moved).unwrap(), second);

    // rows 6 to 8 came after the damage; the snapshot 9.1.0 took on
    // reopening holds rows 1 to 4, and replay does not apply them again
    let before = ["1:before-1", "2:before-2", "3:before-3", "4:before-4"];
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(rows(&mut h), before);
    h.execute("INSERT INTO t VALUES (9, 'after-salvage')")
        .unwrap();
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    let mut h = Database::open_path(&db).unwrap();
    let mut want = before.to_vec();
    want.push("9:after-salvage");
    assert_eq!(rows(&mut h), want);
}

#[test]
fn zero_hole_910_wrote_past_is_refused_then_salvaged() {
    // 9.1.0 read the zeros as empty records, checkpointed past them and
    // acknowledged rows 6 to 8 after that; the bytes cannot tell this
    // from zeros followed by a record never acknowledged, so open drops
    // nothing and names the salvage command
    let db = fixture("wal-910-zero-hole");
    let chunks = sorted_wal_chunks(&with_suffix(&db, ".wal")).unwrap();
    assert_eq!(chunks.len(), 2);
    let first = fs::read(&chunks[0]).unwrap();
    let second = fs::read(&chunks[1]).unwrap();
    // row 5's record would start where row 4's ends
    let hole = 410;
    assert_eq!(first[hole..hole + 80], [0u8; 80]);
    assert_refused_naming_salvage(&db);
    assert_eq!(fs::read(&chunks[0]).unwrap(), first);
    assert_eq!(fs::read(&chunks[1]).unwrap(), second);

    let out = salvage(&db);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains(&format!("at byte {hole}")), "{stdout}");
    assert_eq!(fs::read(&chunks[0]).unwrap(), &first[..hole]);
    let saved = saved_file(&db);
    assert_eq!(fs::read(&saved).unwrap(), &first[hole..]);
    assert!(!chunks[1].exists());
    let moved = with_suffix(
        &saved,
        &format!(".{}", chunks[1].file_name().unwrap().display()),
    );
    assert_eq!(fs::read(&moved).unwrap(), second);

    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(
        rows(&mut h),
        ["1:before-1", "2:before-2", "3:before-3", "4:before-4"]
    );
}

#[test]
fn damage_this_release_wrote_is_salvaged() {
    let dir = scratch("current");
    let db = dir.join("db.spg");
    let mut h = Database::open_path(&db).unwrap();
    h.execute("CREATE TABLE t (id INT NOT NULL PRIMARY KEY, v TEXT)")
        .unwrap();
    for i in 1..=3 {
        h.execute(&format!("INSERT INTO t VALUES ({i}, 'v{}')", i * 111))
            .unwrap();
    }
    h.simulate_crash();
    Database::force_unlock(&db).unwrap();
    let chunk = sorted_wal_chunks(&with_suffix(&db, ".wal"))
        .unwrap()
        .pop()
        .unwrap();
    let mut bytes = fs::read(&chunk).unwrap();
    // a byte of row 2's commit, with row 3 synced after it
    let recs = parse_wal_records(&bytes).unwrap();
    let row2 = recs
        .iter()
        .find(|r| String::from_utf8_lossy(r.sql).contains("v222"))
        .map(|r| r.offset);
    let row3 = recs
        .iter()
        .find(|r| String::from_utf8_lossy(r.sql).contains("v333"))
        .map(|r| r.offset);
    drop(recs);
    let (row2, row3) = (row2.expect("row 2's record"), row3.expect("row 3's record"));
    assert!(row2 < row3);
    bytes[row2 + 12] ^= 0x01;
    fs::write(&chunk, &bytes).unwrap();
    assert_refused_naming_salvage(&db);

    let out = salvage(&db);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cut = fs::read(&chunk).unwrap();
    assert_eq!(cut, &bytes[..row2]);
    assert_eq!(fs::read(saved_file(&db)).unwrap(), &bytes[row2..]);
    let mut h = Database::open_path(&db).unwrap();
    assert_eq!(rows(&mut h), ["1:v111"]);
}

#[test]
fn salvage_refuses_a_database_in_use() {
    let dir = scratch("in-use");
    let db = dir.join("db.spg");
    let mut h = Database::open_path(&db).unwrap();
    h.execute("CREATE TABLE t (id INT)").unwrap();
    let out = salvage(&db);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "salvage ran on an open database");
    assert!(stderr.contains("locked"), "{stderr}");
    drop(h);
}
