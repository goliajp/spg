//! 9.2.0 — an embedded database answers `pg_postmaster_start_time()` with
//! the time it opened, where it was a fixed 2020 instant, and
//! `pg_control_checkpoint()` with its last checkpoint's counters, as
//! PostgreSQL 18.6 keeps them in its control file.
//!
//! A standalone target: the last checkpoint is the process's, so a
//! checkpoint any other test database takes in the same process would
//! change what this one reads.

mod common;

use spg_embedded::Database;
use spg_storage::Value;

fn one(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Bool(b) => String::from(if b { "t" } else { "f" }),
        Value::Text(s) => s.to_string(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn the_start_time_and_the_last_checkpoint_are_this_process_s() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-control-{}", crate::common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
    assert_eq!(
        one(
            &mut db,
            "SELECT pg_postmaster_start_time() <= now() \
             AND pg_postmaster_start_time() > now() - interval '1 day'"
        ),
        "t"
    );
    let past = "SELECT next_oid > 't'::regclass::oid FROM pg_control_checkpoint()";
    db.execute("CREATE TABLE t (i int)").unwrap();
    db.checkpoint().unwrap();
    db.execute("CREATE TABLE u (i int)").unwrap();
    // the counters are the last checkpoint's, as on PostgreSQL 18.6
    assert_eq!(one(&mut db, past), "t");
    assert_eq!(
        one(
            &mut db,
            "SELECT next_oid > 'u'::regclass::oid FROM pg_control_checkpoint()"
        ),
        "f"
    );
}
