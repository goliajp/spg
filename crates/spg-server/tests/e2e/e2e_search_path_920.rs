//! 9.2.0 — a written `public.x` reaches public whatever the search path,
//! and `SET search_path = ''` reaches no schema.
//!
//! Once a path without `public` stopped reaching public's relations by
//! their bare name, statements that name one as `public.x` failed under
//! such a path: `CREATE TABLE public.t (id int PRIMARY KEY)` stopped on an
//! internal error and `INSERT INTO public.t` said the relation did not
//! exist. And an empty path was taken to mean `public`, so a bare name
//! still reached it and a bare CREATE put the relation there. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_written_public_name_reaches_public_off_the_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for path in ["''", "s2"] {
        ok(&mut s, "CREATE SCHEMA IF NOT EXISTS s2");
        ok(&mut s, &format!("SET search_path = {path}"));
        for sql in [
            "CREATE TABLE public.t1 (id int PRIMARY KEY, v text UNIQUE, n int)",
            "CREATE INDEX i1 ON public.t1 (n)",
            "INSERT INTO public.t1 VALUES (1, 'a', 10), (2, 'b', 20)",
            "UPDATE public.t1 SET n = n + 1 WHERE id = 1",
            "DELETE FROM public.t1 WHERE id = 2",
            "CREATE VIEW public.v1 AS SELECT id, n FROM public.t1",
            "CREATE SEQUENCE public.q1",
            "ALTER TABLE public.t1 ADD COLUMN w int DEFAULT 5",
            "ALTER TABLE public.t1 RENAME COLUMN w TO w2",
            "CREATE TABLE public.c1 (id int REFERENCES public.t1(id))",
            "INSERT INTO public.c1 VALUES (1)",
        ] {
            ok(&mut s, sql);
        }
        assert_eq!(one(&mut s, "SELECT * FROM public.v1"), "1|11", "{path}");
        assert_eq!(one(&mut s, "SELECT nextval('public.q1')"), "1", "{path}");
        assert_eq!(
            one(&mut s, "SELECT id, v, n, w2 FROM public.t1"),
            "1|a|11|5",
            "{path}"
        );
        let e = err(&mut s, "INSERT INTO public.c1 VALUES (9)");
        assert!(e.starts_with("23503 "), "{path}: {e}");
        for sql in [
            "TRUNCATE public.c1",
            "DROP VIEW public.v1",
            "DROP TABLE public.c1",
            "DROP TABLE public.t1",
            "DROP SEQUENCE public.q1",
            "RESET search_path",
        ] {
            ok(&mut s, sql);
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_empty_search_path_reaches_no_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t83 (a int)",
        "INSERT INTO t83 VALUES (1)",
        "CREATE INDEX i83 ON t83 (a)",
        "CREATE SEQUENCE q83",
        "CREATE TYPE ct83 AS (x int)",
        "CREATE CONVERSION cv83 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "SET search_path = ''",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT a FROM t83", "42P01 relation \"t83\" does not exist"),
        (
            "SELECT 't83'::regclass",
            "42P01 relation \"t83\" does not exist",
        ),
        ("INSERT INTO t83 VALUES (2)", "42P01 "),
        ("UPDATE t83 SET a = 2", "42P01 "),
        ("DELETE FROM t83", "42P01 "),
        ("CREATE INDEX i84 ON t83 (a)", "42P01 "),
        ("ALTER TABLE t83 ADD COLUMN b int", "42P01 "),
        ("TRUNCATE t83", "42P01 "),
        ("DROP TABLE t83", "42P01 "),
        ("SELECT 'i83'::regclass", "42P01 "),
        ("SELECT nextval('q83')", "42P01 "),
        ("SELECT 'ct83'::regclass", "42P01 "),
        ("SELECT 'f'::regproc", "42883 "),
        (
            "CREATE TABLE t84 (a int)",
            "3F000 no schema has been selected to create in",
        ),
        (
            "CREATE FUNCTION f83() RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "3F000 no schema has been selected to create in",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(want), "{sql}: {e}");
    }
    for (sql, want) in [
        ("SELECT a FROM public.t83", "1"),
        ("SHOW search_path", "\"\""),
        ("SELECT 'public.t83'::regclass", "public.t83"),
        ("SELECT current_schemas(false)", "{}"),
        (
            "SELECT 'public.i83'::regclass, 'public.q83'::regclass, 'public.ct83'::regclass",
            "public.i83|public.q83|public.ct83",
        ),
        (
            "SELECT pg_conversion_is_visible(oid) FROM pg_conversion WHERE conname = 'cv83'",
            "f",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a temporary relation has a schema of its own
    for sql in [
        "CREATE TEMP TABLE tt83 (a int)",
        "CREATE TEMP SEQUENCE tq83",
        "CREATE TEMP VIEW tv83 AS SELECT 1 AS one",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*), nextval('tq83'), (SELECT one FROM tv83) FROM tt83"
        ),
        "0|1|1"
    );
    ok(&mut s, "RESET search_path");
    assert_eq!(one(&mut s, "SELECT count(*) FROM t83"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A bare name that reaches `public` only by falling back past the search
/// path reaches nothing, whichever statement writes it.
#[test]
fn a_bare_name_off_the_path_reaches_nothing() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, a int)",
        "CREATE INDEX ti ON t (a)",
        "CREATE SEQUENCE sq",
        "CREATE VIEW v AS SELECT * FROM t",
        "CREATE MATERIALIZED VIEW mv AS SELECT * FROM t",
        "CREATE FUNCTION trf() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RETURN NEW; END$$",
        "CREATE TRIGGER tr BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION trf()",
        "CREATE POLICY p ON t USING (true)",
        "CREATE SCHEMA s2",
        "SET search_path = s2",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("ALTER TABLE t ADD COLUMN b int", "42P01"),
        ("ALTER TABLE t RENAME TO t9", "42P01"),
        ("ALTER INDEX ti RENAME TO ti9", "42P01"),
        ("ALTER SEQUENCE sq RESTART", "42P01"),
        ("ALTER VIEW v RENAME TO v9", "42P01"),
        ("GRANT SELECT ON t TO PUBLIC", "42P01"),
        ("ANALYZE t", "42P01"),
        ("REFRESH MATERIALIZED VIEW mv", "42P01"),
        ("CREATE TABLE s2.l (LIKE t)", "42P01"),
        ("CREATE TABLE s2.h () INHERITS (t)", "42P01"),
        ("CREATE TABLE s2.f (id int REFERENCES t(id))", "42P01"),
        ("CREATE POLICY p2 ON t USING (true)", "42P01"),
        ("DROP POLICY p ON t", "42P01"),
        ("DROP TRIGGER tr ON t", "42P01"),
        ("CREATE STATISTICS s2.st ON id, a FROM t", "42P01"),
        ("COMMENT ON TABLE t IS 'x'", "42P01"),
        ("COMMENT ON COLUMN t.a IS 'x'", "42P01"),
        ("DROP INDEX ti", "42704"),
        ("DROP SEQUENCE sq", "42P01"),
        ("DROP VIEW v", "42P01"),
        ("DROP MATERIALIZED VIEW mv", "42P01"),
        ("TRUNCATE t", "42P01"),
        ("DROP TABLE t", "42P01"),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(want), "{sql}: {e}");
    }
    // and written with its schema, each reaches public's
    for sql in [
        "ALTER TABLE public.t ADD COLUMN b int",
        "ALTER INDEX public.ti RENAME TO ti9",
        "ALTER SEQUENCE public.sq RESTART WITH 7",
        "COMMENT ON COLUMN public.t.a IS 'pa'",
        "CREATE TABLE s2.h () INHERITS (public.t)",
        "BEGIN",
        "LOCK TABLE public.t",
        "ROLLBACK",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "LOCK TABLE t");
    assert!(e.starts_with("42P01"), "{e}");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "SELECT nextval('public.sq')"), "7");
    assert_eq!(
        one(&mut s, "SELECT col_description('public.t'::regclass, 2)"),
        "pa"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `public.t` names public's table even when the search path reaches
/// another schema's `t` first.
#[test]
fn a_written_public_name_is_not_the_paths() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE public.t (id int PRIMARY KEY, a int)",
        "CREATE TABLE s2.t (id int PRIMARY KEY, a int)",
        "INSERT INTO public.t VALUES (1, 10)",
        "INSERT INTO s2.t VALUES (1, 20)",
        "CREATE SEQUENCE public.q",
        "CREATE SEQUENCE s2.q",
        "CREATE VIEW public.v AS SELECT 1 AS pv",
        "CREATE VIEW s2.v AS SELECT 2 AS sv",
        "CREATE FUNCTION public.trf() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN NEW.a := NEW.a + 1000; RETURN NEW; END$$",
        "SET search_path = s2, public",
        "ALTER SEQUENCE public.q RESTART WITH 50",
        "ALTER VIEW public.v RENAME TO v_pub",
        "CREATE TRIGGER trg BEFORE INSERT ON public.t FOR EACH ROW EXECUTE FUNCTION public.trf()",
        "INSERT INTO public.t VALUES (3, 12)",
        "ALTER TABLE public.t ADD COLUMN pubonly int",
        "COMMENT ON TABLE public.t IS 'pub'",
        "GRANT SELECT ON public.t TO PUBLIC",
        "CREATE TABLE s2.fk (id int REFERENCES public.t(id))",
        "INSERT INTO s2.fk VALUES (3)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT nextval('public.q'), nextval('s2.q')", "50|1"),
        ("SELECT * FROM public.v_pub", "1"),
        ("SELECT * FROM s2.v", "2"),
        (
            "SELECT id, a FROM public.t ORDER BY 1 DESC LIMIT 1",
            "3|1012",
        ),
        ("SELECT count(*) FROM s2.t", "1"),
        (
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_schema = 'public' AND column_name = 'pubonly'",
            "1",
        ),
        (
            "SELECT coalesce(obj_description('public.t'::regclass), '-'), \
             coalesce(obj_description('s2.t'::regclass), '-')",
            "pub|-",
        ),
        (
            "SELECT (SELECT relacl IS NOT NULL FROM pg_class WHERE oid = 'public.t'::regclass), \
             (SELECT relacl IS NOT NULL FROM pg_class WHERE oid = 's2.t'::regclass)",
            "t|f",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "TRUNCATE public.t CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM public.t), (SELECT count(*) FROM s2.t), \
             (SELECT count(*) FROM s2.fk)"
        ),
        "0|1|0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What the binding feeds: a parent read through a child in another
/// schema, a table referencing itself, and the words of the refusal.
#[test]
fn bound_names_reach_children_and_the_table_itself() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE t (id int PRIMARY KEY, a int)",
        "SET search_path = s2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER TABLE t ADD COLUMN b int"),
        "42P01 relation \"t\" does not exist"
    );
    ok(&mut s, "CREATE TABLE s2.h () INHERITS (public.t)");
    ok(&mut s, "INSERT INTO s2.h VALUES (5, 5)");
    assert_eq!(one(&mut s, "SELECT count(*) FROM public.t"), "1");
    for sql in [
        "SET search_path = s2, public",
        "CREATE TABLE s2.tree (id int PRIMARY KEY, up int REFERENCES tree(id))",
        "INSERT INTO s2.tree VALUES (1, NULL), (2, 1)",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "INSERT INTO s2.tree VALUES (3, 9)");
    assert!(e.starts_with("23503 "), "{e}");
    assert_eq!(
        one(
            &mut s,
            "SELECT confrelid::regclass::text FROM pg_constraint WHERE conname = 'tree_up_fkey'"
        ),
        "tree"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
