//! 9.2.0 — `ALTER … SET DEFAULT nextval('s')` draws from `s`.
//!
//! It was turned into an implicit counter of the column's own: rows got
//! 1, 2 where PostgreSQL gives the named sequence's 100, 101, the sequence
//! never moved, a `c_n_seq` appeared in `pg_class` and the dump, and the
//! statement said `relation "q" already exists, skipping`. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_default_set_to_nextval_draws_from_that_sequence() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE q START 100",
        "CREATE TABLE c1 (id int, n int DEFAULT nextval('q'))",
        "CREATE TABLE c2 (id int, n int)",
        "CREATE TABLE c3 (id int, n int)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "ALTER TABLE c2 ALTER COLUMN n SET DEFAULT nextval('q')",
        "ALTER TABLE c3 ALTER n SET DEFAULT nextval('q'::regclass)",
    ] {
        assert_eq!(notices(&mut s, sql), vec![], "{sql}");
    }
    for t in ["c1", "c2", "c3"] {
        ok(&mut s, &format!("INSERT INTO {t} (id) VALUES (1)"));
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT n FROM c1 UNION ALL SELECT n FROM c2 UNION ALL SELECT n FROM c3"
            ),
            ["100", "101", "102"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT column_default FROM information_schema.columns \
                 WHERE table_name IN ('c2', 'c3') AND column_name = 'n' ORDER BY table_name"
            ),
            ["nextval('q'::regclass)", "nextval('q'::regclass)"]
        );
        assert_eq!(
            ok(s, "SELECT relname FROM pg_class WHERE relkind = 'S'"),
            ["q"]
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What `pg_dump` writes for a serial column, restored: the dump's
/// `setval` decides where numbering goes on.
#[test]
fn a_dumped_serial_column_restores_with_its_sequence() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id integer NOT NULL, k text)",
        "CREATE SEQUENCE t_id_seq AS integer START WITH 1 INCREMENT BY 1 NO MINVALUE NO MAXVALUE CACHE 1",
        "ALTER SEQUENCE t_id_seq OWNED BY t.id",
        "ALTER TABLE ONLY t ALTER COLUMN id SET DEFAULT nextval('t_id_seq'::regclass)",
        "INSERT INTO t VALUES (1, 'a'), (2, 'b'), (7, 'c')",
        "SELECT pg_catalog.setval('t_id_seq', 7, true)",
        "INSERT INTO t (k) VALUES ('d')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT id FROM t WHERE k = 'd'"), "8");
    assert_eq!(
        one(&mut s, "SELECT pg_get_serial_sequence('t', 'id')"),
        "public.t_id_seq"
    );
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_class WHERE relkind = 'S'"),
        "1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
