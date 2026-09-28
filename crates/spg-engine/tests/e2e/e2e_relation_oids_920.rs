//! 9.2.0 — a table or view keeps the OID it was given, and every catalog
//! names it by that one number.
//!
//! Relations were numbered by position. DROP TABLE moved the last table
//! into the dropped one's slot, so that table took the dropped one's OID
//! (measured on the published 9.1.0: `tc` 16386 -> 16384 after dropping
//! `ta`), and a view whose name sorted first moved every view after it.
//! Ten catalogs counted the position themselves, several over a
//! different list than `pg_class` (visible tables only, sorted names, or
//! the listed name looked up by key), so a join between them came back
//! empty for a table in a schema or next to another session's temporary
//! table. PostgreSQL 18.6 keeps an OID through renames, SET SCHEMA,
//! TRUNCATE and CLUSTER, and changes it only when the object is rebuilt.

use crate::e2e_engine_handles_920::{cells, root, write, write_in};
use spg_engine::Engine;

fn oid(e: &mut Engine, rel: &str) -> String {
    cells(e, &format!("SELECT '{rel}'::regclass::oid"))
}

#[test]
fn a_table_and_a_view_keep_their_oids_whatever_happens_around_them() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE ta (a int)",
        "CREATE TABLE tb (a int)",
        "CREATE TABLE tc (a int)",
        "CREATE VIEW vm AS SELECT 1 AS x",
    ] {
        write(&mut a, sql);
    }
    let (ta, tb, tc, vm) = (
        oid(&mut a, "ta"),
        oid(&mut a, "tb"),
        oid(&mut a, "tc"),
        oid(&mut a, "vm"),
    );
    for sql in [
        "DROP TABLE ta",
        "CREATE VIEW va AS SELECT 2 AS x",
        "CREATE TABLE t0 (a int)",
        "ALTER TABLE tc RENAME TO tz",
        "ALTER VIEW vm RENAME TO vz",
        "CREATE OR REPLACE VIEW vz AS SELECT 3 AS x",
        "TRUNCATE tb",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        (oid(&mut a, "tb"), oid(&mut a, "tz"), oid(&mut a, "vz")),
        (tb.clone(), tc.clone(), vm.clone())
    );
    // A dropped table's number names nothing (PG 18.6 prints the number).
    assert_eq!(cells(&mut a, &format!("SELECT {ta}::regclass")), ta);
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(
        (oid(&mut b, "tb"), oid(&mut b, "tz"), oid(&mut b, "vz")),
        (tb, tc, vm)
    );
}

#[test]
fn two_transactions_creating_tables_get_two_oids_in_commit_order() {
    let r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(&mut a, ta, "CREATE TABLE t1 (a int)").unwrap();
    write_in(&mut b, tb, "CREATE TABLE t2 (a int)").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    let (t1, t2): (u64, u64) = (
        oid(&mut a, "t1").parse().unwrap(),
        oid(&mut a, "t2").parse().unwrap(),
    );
    assert!(t2 < t1, "t2={t2} t1={t1}");
}

#[test]
fn every_catalog_names_a_table_by_the_same_oid() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE early (a int)",
        "CREATE SCHEMA sx",
        "CREATE TABLE sx.pt (id int PRIMARY KEY, v int CHECK (v > 0)) PARTITION BY RANGE (id)",
        "CREATE TABLE sx.pc PARTITION OF sx.pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE sx.t (id int PRIMARY KEY, v int CHECK (v > 0))",
        "CREATE INDEX sx_t_v ON sx.t (v)",
        "ALTER TABLE sx.t ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON sx.t USING (true)",
        "CREATE RULE r AS ON UPDATE TO sx.t DO INSTEAD NOTHING",
        "INSERT INTO sx.t VALUES (1, 1)",
        "ANALYZE sx.t",
        "DROP TABLE early",
    ] {
        write(&mut a, sql);
    }
    let t = oid(&mut a, "sx.t");
    for (surface, sql) in [
        ("pg_class", "SELECT oid FROM pg_class WHERE relname = 't'"),
        (
            "pg_attribute",
            "SELECT DISTINCT attrelid FROM pg_attribute WHERE attname = 'v' AND attrelid = 'sx.t'::regclass",
        ),
        (
            "pg_constraint",
            "SELECT DISTINCT conrelid FROM pg_constraint WHERE conname = 't_v_check'",
        ),
        (
            "pg_index",
            "SELECT DISTINCT indrelid FROM pg_index WHERE indexrelid = 'sx.sx_t_v'::regclass",
        ),
        (
            "pg_policy",
            "SELECT polrelid FROM pg_policy WHERE polname = 'p'",
        ),
        (
            "pg_rewrite",
            "SELECT ev_class FROM pg_rewrite WHERE rulename = 'r'",
        ),
        (
            "pg_stat_user_tables",
            "SELECT relid FROM pg_stat_user_tables WHERE relname = 't'",
        ),
        (
            "pg_statistic",
            "SELECT DISTINCT starelid FROM pg_statistic WHERE starelid = 'sx.t'::regclass",
        ),
    ] {
        assert_eq!(cells(&mut a, sql), t, "{surface}");
    }
    assert_eq!(
        cells(
            &mut a,
            "SELECT inhrelid::regclass || ' ' || inhparent::regclass FROM pg_inherits"
        ),
        "sx.pc sx.pt"
    );
}

#[test]
fn a_statement_and_a_temporary_table_take_no_number_a_restart_would_not() {
    let r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE first (a int)");
    let first: u64 = oid(&mut a, "first").parse().unwrap();
    // A CTE's working table and a temporary table are not replayed as DDL
    // on recovery, so the catalog's counter must not move for them.
    write(
        &mut a,
        "WITH w AS (INSERT INTO first VALUES (1) RETURNING a) SELECT count(*) FROM w",
    );
    write(&mut a, "CREATE TEMP TABLE scratch (a int)");
    let scratch: u64 = oid(&mut a, "scratch").parse().unwrap();
    assert!(
        scratch >= u64::from(spg_storage::TRANSIENT_OID_FLOOR),
        "{scratch}"
    );
    write(&mut a, "CREATE TABLE second (a int)");
    assert_eq!(oid(&mut a, "second").parse::<u64>().unwrap(), first + 1);
}
