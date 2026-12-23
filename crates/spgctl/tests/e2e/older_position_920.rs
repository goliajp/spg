//! `revert`, `wal-lint` and `verify-pitr` on logs and an image 9.1.0 wrote,
//! whose texts call `position(a, b)` for `POSITION(a IN b)`: a value they
//! read otherwise breaks a CHECK of the log, or is another number.

use std::path::{Path, PathBuf};
use std::process::Command;

use spg_embedded::{Database, Value};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/position-910")
        .join(name)
}

fn dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-older-position-{label}-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `spg` with `args`, which succeeds; what it printed.
fn spg(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_spg"))
        .args(args)
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{args:?}: {said}");
    said
}

/// The numbers `sql` reads from the database file at `path`.
fn numbers(path: &Path, sql: &str) -> Vec<i32> {
    let mut db = Database::restore(&std::fs::read(path).unwrap()).unwrap();
    let rows = db.query(sql).unwrap();
    rows.iter()
        .map(|r| match r[0] {
            Value::Int(n) => n,
            ref other => panic!("{sql}: {other:?}"),
        })
        .collect()
}

const CALLS: [&str; 5] = [
    "SELECT n FROM r_b ORDER BY id",
    "SELECT n FROM r_q ORDER BY id",
    "SELECT n FROM r_c ORDER BY id",
    "SELECT p FROM v_b ORDER BY id",
    "SELECT position('l' IN a) FROM t ORDER BY id",
];

#[test]
fn revert_reads_an_older_server_log() {
    let out = dir("revert").join("out.db");
    let log = fixture("fol-wal/d.wal");
    let args = ["revert", "--wal", log.to_str().unwrap(), "--to-seq", "1000"];
    spg(&[&args[..], &["--out", out.to_str().unwrap()]].concat());
    for sql in CALLS {
        assert_eq!(numbers(&out, sql), [3, 4], "{sql}");
    }
    assert_eq!(numbers(&out, "SELECT n FROM d_b"), [3]);
    assert_eq!(numbers(&out, "SELECT f_b('hello')"), [3]);
}

#[test]
fn wal_lint_reads_an_older_server_log() {
    let empty = dir("lint").join("empty.db");
    std::fs::write(&empty, spg_engine::Engine::new().snapshot()).unwrap();
    let log = fixture("fol-wal/d.wal");
    let schema = empty.to_str().unwrap();
    spg(&[
        "wal-lint",
        log.to_str().unwrap(),
        "--against-schema",
        schema,
    ]);
}

#[test]
fn revert_wal_to_seq_reads_an_older_embedded_log() {
    let out = dir("embedded").join("out.db");
    for log in ["emb-wal-statements", "emb-wal"] {
        let log = fixture(log).join("d.spgdb.wal");
        spg_embedded::revert_wal_to_seq(&log, 1000, &out).unwrap();
        for x in ["b", "q", "c"] {
            let sql = format!("SELECT n FROM r_{x} ORDER BY id");
            assert_eq!(numbers(&out, &sql), [3, 4, 3], "{sql}");
        }
        assert_eq!(numbers(&out, "SELECT n FROM d_b"), [3]);
        assert_eq!(numbers(&out, "SELECT f_b('hello')"), [3]);
    }
}

#[test]
fn verify_pitr_reads_an_older_embedded_log() {
    let backup = dir("verify");
    let empty = spg_engine::Engine::new().snapshot();
    std::fs::write(backup.join("snapshot.spg"), empty).unwrap();
    let wal = backup.join("wal");
    std::fs::create_dir(&wal).unwrap();
    for entry in std::fs::read_dir(fixture("emb-wal-statements/d.spgdb.wal")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), wal.join(entry.file_name())).unwrap();
    }
    let said = spg(&[
        "verify-pitr",
        "--write-missing-checksums",
        "--dir",
        backup.to_str().unwrap(),
    ]);
    assert!(said.contains("records replayed cleanly"), "{said}");
}
