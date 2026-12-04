// SAFETY: this is a standalone single-test binary so the env op
// can't race a concurrent reader thread (same argument the
// existing redo_recovery.rs uses). All three v7.37.8 assertions
// are folded into ONE test function so libtest can't schedule
// them in parallel and have one's env mutation race another's
// read.
#![allow(unsafe_code)]
//! v7.37.8 — `SPG_WAL_ROW_REDO` default flipped OFF → ON.
//!
//! **Why** (mailrs 4th-recurrence root cause): row records replay in
//! O(changed rows) instead of re-executing SQL in O(records ×
//! catalog_rows). They shipped opt-in (`SPG_WAL_ROW_REDO=1`), and mailrs
//! never set the env var; every container restart paid the SQL replay
//! tax. v7.37.8 flipped the default ON so an upgrade alone delivers the
//! fix. Since 9.2.0 the row record names each row by its key.
//!
//! One test, three sub-assertions in series, each reading the record an
//! autocommit INSERT into a keyed table wrote:
//! 1. Default (env unset) → a row record.
//! 2. `SPG_WAL_ROW_REDO=0` → the statement's SQL.
//! 3. `SPG_WAL_ROW_REDO=1` → a row record.

mod common;

use spg_embedded::{Database, parse_wal_records, sorted_wal_chunks};

/// A row record: the INSERT's rows, addressed by key.
const ROW_CHANGES: u8 = 0x16;
/// An autocommit statement's SQL.
const AUTO_COMMIT_SQL: u8 = 0x10;

fn tmpdir(suffix: &str) -> std::path::PathBuf {
    let nanos = crate::common::unique_nanos();
    let pid = std::process::id();
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-v37_8-{suffix}-{pid}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The type of the record an INSERT into a keyed table wrote.
fn insert_record_type(suffix: &str) -> u8 {
    let dir = tmpdir(suffix);
    let db_path = dir.join("t.spg");
    {
        let mut db = Database::open_path(&db_path).expect("open");
        db.execute("CREATE TABLE t (id INT PRIMARY KEY)").unwrap();
        db.execute("INSERT INTO t VALUES (1)").unwrap();
        db.simulate_crash();
    }
    let mut types = Vec::new();
    for chunk in sorted_wal_chunks(&dir.join("t.spg.wal")).unwrap() {
        let bytes = std::fs::read(chunk).unwrap();
        for r in parse_wal_records(&bytes).unwrap() {
            if r.type_byte == ROW_CHANGES
                || (r.type_byte == AUTO_COMMIT_SQL && r.sql.starts_with(b"INSERT"))
            {
                types.push(r.type_byte);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(types.len(), 1, "one record for the INSERT: {types:?}");
    types[0]
}

#[test]
fn v37_8_row_redo_default_on_and_overrides() {
    // ===== 1. Default ON: env unset → row records =====
    // SAFETY: single-test binary, no concurrent env reader.
    unsafe {
        std::env::remove_var("SPG_WAL_ROW_REDO");
    }
    assert_eq!(
        insert_record_type("default"),
        ROW_CHANGES,
        "default ON: an INSERT is logged as its rows without SPG_WAL_ROW_REDO set"
    );

    // ===== 2. Operator opt-out: SPG_WAL_ROW_REDO=0 → SQL =====
    // SAFETY: see (1).
    unsafe {
        std::env::set_var("SPG_WAL_ROW_REDO", "0");
    }
    assert_eq!(
        insert_record_type("optout"),
        AUTO_COMMIT_SQL,
        "SPG_WAL_ROW_REDO=0: an INSERT is logged as its SQL"
    );

    // ===== 3. Explicit opt-in: SPG_WAL_ROW_REDO=1 → still ON =====
    // SAFETY: see (1).
    unsafe {
        std::env::set_var("SPG_WAL_ROW_REDO", "1");
    }
    assert_eq!(
        insert_record_type("optin"),
        ROW_CHANGES,
        "SPG_WAL_ROW_REDO=1: an INSERT is logged as its rows"
    );

    // Clean up env for any subsequent process state.
    // SAFETY: see (1).
    unsafe {
        std::env::remove_var("SPG_WAL_ROW_REDO");
    }
}
