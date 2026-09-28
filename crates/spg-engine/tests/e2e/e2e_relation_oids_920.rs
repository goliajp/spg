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
    write_in(&mut a, ta, "CREATE TABLE t1 (a serial)").unwrap();
    write_in(&mut b, tb, "CREATE TABLE t2 (a serial)").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    let (t1, t2): (u64, u64) = (
        oid(&mut a, "t1").parse().unwrap(),
        oid(&mut a, "t2").parse().unwrap(),
    );
    assert!(t2 < t1, "t2={t2} t1={t1}");
    // Each serial column's sequence is keyed by its table's number, which
    // the later commit's table changed.
    assert_eq!(
        cells(
            &mut a,
            "SELECT count(DISTINCT oid) FROM pg_class WHERE relname IN ('t1_a_seq', 't2_a_seq')"
        ),
        "2"
    );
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

#[test]
fn a_sequence_keeps_its_oid_and_a_serial_column_keeps_its_sequence() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SEQUENCE sb",
        "CREATE SEQUENCE sc",
        "CREATE TABLE st (id serial, v int)",
    ] {
        write(&mut a, sql);
    }
    let (sb, sc, sid) = (
        oid(&mut a, "sb"),
        oid(&mut a, "sc"),
        oid(&mut a, "st_id_seq"),
    );
    for sql in [
        "CREATE SEQUENCE sa",
        "DROP SEQUENCE sb",
        "CREATE TABLE s0 (id serial)",
        "ALTER SEQUENCE sc RENAME TO sz",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        (oid(&mut a, "sz"), oid(&mut a, "st_id_seq")),
        (sc, sid.clone())
    );
    assert_eq!(cells(&mut a, &format!("SELECT {sb}::regclass")), sb);
    // Every catalog names the serial column's sequence by one number.
    assert_eq!(
        cells(
            &mut a,
            "SELECT (SELECT oid FROM pg_class WHERE relname = 'st_id_seq') || ' ' || \
             pg_get_serial_sequence('st', 'id')::regclass::oid || ' ' || \
             (SELECT seqrelid FROM pg_sequence WHERE seqrelid = 'st_id_seq'::regclass)"
        ),
        format!("{sid} {sid} {sid}")
    );
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut b = Engine::restore(catalog);
    assert_eq!(oid(&mut b, "st_id_seq"), sid);
    write(&mut a, "DROP TABLE st");
    assert_eq!(cells(&mut a, &format!("SELECT {sid}::regclass")), sid);
}

/// Every way a column comes to imply a sequence gives that sequence an
/// OID: `pg_class` asks for each one, and a sequence without one would
/// stop the query.
#[test]
fn every_implied_sequence_has_an_oid() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE p1 (id serial PRIMARY KEY, a int)",
        "ALTER TABLE p1 ADD COLUMN b bigserial",
        "CREATE TABLE p2 (id int NOT NULL, a int)",
        "CREATE SEQUENCE p2_id_seq2",
        "ALTER TABLE p2 ALTER COLUMN id SET DEFAULT nextval('p2_id_seq2')",
        "CREATE TABLE p3 (LIKE p1 INCLUDING ALL)",
        "CREATE TABLE p4 (id int GENERATED ALWAYS AS IDENTITY, x int)",
        "ALTER TABLE p4 ALTER COLUMN id DROP IDENTITY",
        "CREATE TABLE p5 (id int NOT NULL)",
        "ALTER TABLE p5 ALTER COLUMN id ADD GENERATED BY DEFAULT AS IDENTITY",
        "CREATE TEMP TABLE p6 (id serial)",
        "CREATE TABLE p7 AS SELECT 1 AS x",
        "ALTER TABLE p1 RENAME COLUMN b TO bb",
        "ALTER TABLE p1 DROP COLUMN a",
    ] {
        write(&mut a, sql);
    }
    let listed = cells(
        &mut a,
        "SELECT count(*) = count(DISTINCT oid) FROM pg_class WHERE relkind = 'S'",
    );
    assert_eq!(listed, "true");
}

#[test]
fn an_index_keeps_its_oid_whatever_happens_around_it() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE first (a int PRIMARY KEY)",
        "CREATE TABLE ix (id int, v int, w int, CONSTRAINT ix_w_key UNIQUE (w))",
        "CREATE INDEX ix_a ON ix (id)",
        "CREATE INDEX ix_b ON ix (v)",
    ] {
        write(&mut a, sql);
    }
    let (b, w) = (oid(&mut a, "ix_b"), oid(&mut a, "ix_w_key"));
    let a_oid = oid(&mut a, "ix_a");
    for sql in [
        "DROP INDEX ix_a",
        "DROP TABLE first",
        "CREATE INDEX ix_0 ON ix (w)",
        "ALTER INDEX ix_b RENAME TO ix_z",
        "ALTER TABLE ix RENAME CONSTRAINT ix_w_key TO ix_w_uq",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        (oid(&mut a, "ix_z"), oid(&mut a, "ix_w_uq")),
        (b.clone(), w)
    );
    assert_eq!(
        cells(
            &mut a,
            &format!(
                "SELECT (SELECT oid FROM pg_class WHERE relname = 'ix_z') || ' ' || \
                 (SELECT indexrelid FROM pg_index WHERE indexrelid = {b})"
            )
        ),
        format!("{b} {b}")
    );
    assert_eq!(cells(&mut a, &format!("SELECT {a_oid}::regclass")), a_oid);
    let catalog =
        spg_storage::Catalog::deserialize(&a.enter_read().snapshot()).expect("snapshot loads");
    let mut c = Engine::restore(catalog);
    assert_eq!(oid(&mut c, "ix_z"), b);
}

#[test]
fn two_transactions_creating_indexes_get_two_oids() {
    let r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE ci1 (x int)");
    write(&mut a, "CREATE TABLE ci2 (y int)");
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(&mut a, ta, "CREATE INDEX ci_x ON ci1 (x)").unwrap();
    write_in(&mut b, tb, "CREATE INDEX ci_y ON ci2 (y)").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    let (x, y): (u64, u64) = (
        oid(&mut a, "ci_x").parse().unwrap(),
        oid(&mut a, "ci_y").parse().unwrap(),
    );
    assert!(y < x, "ci_y={y} ci_x={x}");
}

/// A constraint SPG enforces without a stored index still has the index row
/// PostgreSQL gives it; renaming the constraint renames that index, which
/// keeps its OID.
#[test]
fn a_constraints_own_index_keeps_its_oid_through_a_rename() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE vx (a int, b int)",
        "ALTER TABLE vx ADD CONSTRAINT vx_ab UNIQUE (a, b)",
    ] {
        write(&mut a, sql);
    }
    let ab = oid(&mut a, "vx_ab");
    write(&mut a, "ALTER TABLE vx RENAME CONSTRAINT vx_ab TO vx_ba");
    assert_eq!(oid(&mut a, "vx_ba"), ab);
}

/// Tables created in two transactions are renumbered in commit order; the
/// indexes of the later one follow its table's new number.
#[test]
fn indexes_follow_their_table_when_a_commit_renumbers_it() {
    let r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let ta = a.alloc_tx_id();
    let tb = b.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(&mut a, ta, "CREATE TABLE k1 (id int PRIMARY KEY, v int)").unwrap();
    write_in(&mut a, ta, "CREATE INDEX k1_v ON k1 (v)").unwrap();
    write_in(&mut b, tb, "CREATE TABLE k2 (id int PRIMARY KEY)").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "COMMIT").unwrap();
    assert_eq!(
        cells(
            &mut a,
            "SELECT count(DISTINCT oid) FROM pg_class WHERE relname IN ('k1_pkey', 'k1_v', 'k2_pkey')"
        ),
        "3"
    );
}
