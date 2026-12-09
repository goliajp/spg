//! 9.2.0 — an embedded database answers `pg_postmaster_start_time()` with
//! the time it opened, where it was a fixed 2020 instant, and
//! `pg_control_checkpoint()` with its last checkpoint's counters, as
//! PostgreSQL 18.6 keeps them in its control file.
//! Each database reports its own last checkpoint, as each PostgreSQL data
//! directory has its own control file, also with another database of the
//! same process checkpointing after it.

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

fn open_fresh(name: &str) -> Database {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-control-{name}-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    Database::open_path(dir.join("d.spgdb")).unwrap()
}

#[test]
fn each_database_reports_its_own_last_checkpoint() {
    let row = "SELECT next_oid::text || ' ' || next_xid || ' ' || checkpoint_time::text \
               FROM pg_control_checkpoint()";
    let mut a = open_fresh("a");
    a.execute("CREATE TABLE ta (i int)").unwrap();
    a.checkpoint().unwrap();
    let a_then = one(&mut a, row);
    // a control file keeps whole seconds: B's checkpoint lands in a later one
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut b = open_fresh("b");
    for t in ["tb1", "tb2", "tb3"] {
        b.execute(&format!("CREATE TABLE {t} (i int)")).unwrap();
    }
    b.checkpoint().unwrap();
    let b_then = one(&mut b, row);
    assert_ne!(a_then, b_then);
    assert_eq!(one(&mut a, row), a_then);
    assert_eq!(
        one(
            &mut b,
            "SELECT next_oid > 'tb3'::regclass::oid FROM pg_control_checkpoint()"
        ),
        "t"
    );
}
