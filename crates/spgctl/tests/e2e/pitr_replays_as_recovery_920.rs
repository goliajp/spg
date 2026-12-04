//! 9.2.0 — `spg pitr-restore` replays a log as recovery replays it. The
//! log here holds a chunk spg-embedded 9.1.0 wrote (the fixture
//! `xtests/upgrade-fixtures/replay-resolution/embedded-910-wal`, whose
//! `INSERT INTO t VALUES (1, num_nulls(1,'abc'))` ran the built-in there
//! and fails as this release runs it), then a chunk this release wrote,
//! with a DO that failed after its COMMIT. A restore stopped on the first
//! of them, with "unknown WAL record type 0x14" on the second.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use spg_embedded::{Database, parse_wal_records};

const T: &str = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM t";
const U: &str = "SELECT string_agg(a || b, ',' ORDER BY a) FROM u";
const KEPT_COMMITS: u8 = 0x14;

fn answer(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap();
    rows.iter()
        .map(|r| spg_engine::eval::value_to_text(&r[0]))
        .collect::<Vec<_>>()
        .join("\n")
}

fn wal_chunks(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "wal"))
        .collect();
    v.sort();
    v
}

fn copy_chunks(chunks: &[PathBuf], to: &Path) {
    fs::create_dir_all(to).unwrap();
    for c in chunks {
        fs::copy(c, to.join(c.file_name().unwrap())).unwrap();
    }
}

/// (commit LSN, commit time, record type) of every record in `chunks`.
fn records(chunks: &[PathBuf]) -> Vec<(Option<u64>, Option<i64>, u8)> {
    let mut out = Vec::new();
    for c in chunks {
        let bytes = fs::read(c).unwrap();
        for r in parse_wal_records(&bytes).unwrap() {
            out.push((r.commit_lsn, r.commit_unix_us, r.type_byte));
        }
    }
    out
}

/// The 9.1.0 chunk as 9.1.0 left it, then the chunk this release wrote
/// after opening it: `<dir>/log`, with the 9.1.0 chunk's records.
fn mixed_log(dir: &Path) -> (PathBuf, Vec<PathBuf>) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/embedded-910-wal/d.spgdb.wal");
    let old = wal_chunks(&fixture);
    let live = dir.join("live");
    copy_chunks(&old, &live.join("d.spgdb.wal"));
    let db_path = live.join("d.spgdb");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.execute("INSERT INTO t VALUES (4, num_nulls(1, 2))")
            .unwrap();
        let late = db.execute(
            "DO $$ BEGIN INSERT INTO t VALUES (5, 0); COMMIT; INSERT INTO t VALUES (6, 0); \
             RAISE EXCEPTION 'late'; END $$",
        );
        assert!(late.is_err(), "{late:?}");
        db.execute("UPDATE u SET b = 'w' WHERE a = 1").unwrap();
        assert_eq!(answer(&mut db, T), "1:0,2:0,3:10,4:42,5:0");
        assert_eq!(answer(&mut db, U), "1w,2z");
        db.simulate_crash();
    }
    Database::force_unlock(&db_path).unwrap();
    // opening checkpointed the 9.1.0 chunk; what came after is in new ones
    let names: Vec<_> = old.iter().map(|c| c.file_name().unwrap()).collect();
    let new: Vec<PathBuf> = wal_chunks(&live.join("d.spgdb.wal"))
        .into_iter()
        .filter(|c| !names.contains(&c.file_name().unwrap()))
        .collect();
    assert_ne!(new.len(), 0);
    let log = dir.join("log");
    copy_chunks(&old, &log);
    copy_chunks(&new, &log);
    (log, old)
}

/// `spg pitr-restore` of `log` from an empty snapshot to `to`; the restored database.
fn pitr(dir: &Path, log: &Path, to: &str) -> Database {
    let snap = dir.join("empty.snap");
    fs::write(&snap, spg_engine::Engine::new().snapshot()).unwrap();
    let out_path = dir.join(format!("restored-{to}"));
    let out = Command::new(env!("CARGO_BIN_EXE_spg"))
        .args(["pitr-restore", "--snapshot"])
        .arg(&snap)
        .arg("--wal")
        .arg(log)
        .args(["--to", to, "--target"])
        .arg(&out_path)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stderr.is_empty(),
        "pitr-restore --to {to}: {stderr}"
    );
    Database::restore(&fs::read(&out_path).unwrap()).unwrap()
}

#[test]
fn a_log_with_a_910_chunk_and_kept_commits_restores_as_recovery_replays_it() {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-pitr-recovery-{}",
        crate::common::unique_nanos()
    ));
    let (log, old) = mixed_log(&dir);
    let all = records(&wal_chunks(&log));
    let kept = all
        .iter()
        .find(|r| r.2 == KEPT_COMMITS)
        .expect("a 0x14 record");
    let kept_lsn = kept.0.unwrap();

    // recovery of the same log, with no snapshot
    let rec = dir.join("rec");
    copy_chunks(&wal_chunks(&log), &rec.join("d.spgdb.wal"));
    let mut recovered = Database::open_path(rec.join("d.spgdb")).unwrap();
    let want = (answer(&mut recovered, T), answer(&mut recovered, U));
    assert_eq!(want, ("1:0,2:0,3:10,4:42,5:0".into(), "1w,2z".into()));

    let mut db = pitr(&dir, &log, &u64::MAX.to_string());
    assert_eq!((answer(&mut db, T), answer(&mut db, U)), want);

    // to the end of what 9.1.0 wrote, by time
    let old_records = records(&old);
    let old_end = old_records.iter().filter_map(|r| r.1).max().unwrap();
    let first_new = all
        .iter()
        .filter(|r| r.0 > old_records.iter().filter_map(|r| r.0).max());
    assert!(first_new.filter_map(|r| r.1).all(|ts| ts > old_end));
    let mut db = pitr(&dir, &log, &format!("{old_end}us"));
    assert_eq!(answer(&mut db, T), "1:0,2:0,3:10");
    assert_eq!(answer(&mut db, U), "1x,2z");

    // to the DO that failed after its COMMIT, and to just before it
    let mut db = pitr(&dir, &log, &kept_lsn.to_string());
    assert_eq!(answer(&mut db, T), "1:0,2:0,3:10,4:42,5:0");
    assert_eq!(answer(&mut db, U), "1x,2z");
    let mut db = pitr(&dir, &log, &(kept_lsn - 1).to_string());
    assert_eq!(answer(&mut db, T), "1:0,2:0,3:10,4:42");
    drop(recovered);
    let _ = fs::remove_dir_all(&dir);
}
