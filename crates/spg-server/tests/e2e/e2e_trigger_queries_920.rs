//! 9.2.0 — a trigger's body may query (EXISTS, a scalar subquery, SELECT
//! INTO, FOR … IN SELECT) and call a user function, as on PostgreSQL
//! 18.6; SPG failed every one, `subquery reached row eval`, every release.
//! The queries read a snapshot taken as the statement began, so one that
//! reads the table the statement writes, which PG answers with the rows
//! written so far, is refused rather than answered from before them.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_trigger_body_queries_other_tables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int, c text)",
        "CREATE TABLE u (a int, w int)",
        "INSERT INTO u VALUES (1, 10), (2, 20), (5, 50)",
        "CREATE FUNCTION dbl(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x * 2; END $$",
        "CREATE FUNCTION wsum() RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE s int; BEGIN SELECT sum(w) INTO s FROM u; RETURN s; END $$",
        "CREATE FUNCTION bi() RETURNS trigger LANGUAGE plpgsql AS $$ \
         DECLARE n int; r record; tot int := 0; BEGIN \
         IF EXISTS (SELECT 1 FROM u WHERE u.a = NEW.a) THEN NEW.c := 'known'; ELSE NEW.c := 'new'; END IF; \
         SELECT count(*) INTO n FROM u WHERE u.a <= NEW.a; \
         FOR r IN SELECT w FROM u WHERE u.a <= NEW.a LOOP tot := tot + r.w; END LOOP; \
         NEW.b := n * 1000 + tot + dbl(NEW.a) + (SELECT max(w) FROM u) + wsum(); \
         RETURN NEW; END $$",
        "CREATE TRIGGER bt BEFORE INSERT OR UPDATE ON t FOR EACH ROW EXECUTE FUNCTION bi()",
        "INSERT INTO t VALUES (1, 0, ''), (3, 0, '')",
        "UPDATE t SET a = 5 WHERE a = 3",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(&mut s, "SELECT * FROM t ORDER BY a"),
        "1|1142|known\n5|3220|known\n"
    );
    ok(
        &mut s,
        "CREATE FUNCTION ad() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE NOTICE 'gone % of %', OLD.a, (SELECT count(*) FROM u); RETURN OLD; END $$",
    );
    ok(
        &mut s,
        "CREATE TRIGGER dt AFTER DELETE ON t FOR EACH ROW EXECUTE FUNCTION ad()",
    );
    let r = run(&mut s, "DELETE FROM t WHERE a = 1", "");
    assert_eq!(r.notices, ["gone 1 of 3"]);
    // a table found along the search path
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.lookup (k int)",
        "INSERT INTO s2.lookup VALUES (99)",
        "CREATE FUNCTION li() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN NEW.b := (SELECT k FROM lookup); RETURN NEW; END $$",
        "CREATE TABLE v (a int, b int)",
        "CREATE TRIGGER lt BEFORE INSERT ON v FOR EACH ROW EXECUTE FUNCTION li()",
        "SET search_path = s2, public",
        "INSERT INTO v VALUES (1, 0)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT * FROM v"), "1|99\n");
    // the table its own statement writes
    for sql in [
        "CREATE FUNCTION own() RETURNS trigger LANGUAGE plpgsql AS \
         $$ DECLARE c int; BEGIN SELECT count(*) INTO c FROM v; RETURN NEW; END $$",
        "CREATE TRIGGER ot BEFORE INSERT ON v FOR EACH ROW EXECUTE FUNCTION own()",
    ] {
        ok(&mut s, sql);
    }
    // the statement has written no row before this one: the table as it was
    let r = run(&mut s, "INSERT INTO v VALUES (2, 0)", "");
    assert_eq!(r.error, None);
    assert_eq!(rows(&mut s, "SELECT * FROM v ORDER BY a"), "1|99\n2|99\n");
    // the queries run as the session's role, with its privileges
    for sql in [
        "RESET search_path",
        "CREATE TABLE p (a int, b int)",
        "CREATE FUNCTION pc() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN NEW.b := (SELECT count(*) FROM u); RETURN NEW; END $$",
        "CREATE TRIGGER pt BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION pc()",
        "CREATE ROLE w",
        "GRANT INSERT, SELECT ON p TO w",
        "SET ROLE w",
    ] {
        ok(&mut s, sql);
    }
    let r = run(&mut s, "INSERT INTO p VALUES (1, 0)", "");
    assert_eq!(
        r.error.as_deref(),
        Some("42501: permission denied for table u")
    );
    assert_eq!(
        r.context.as_deref(),
        Some(
            "PL/pgSQL assignment \"NEW.b := (SELECT count(*) FROM u)\"\n\
             PL/pgSQL function pc() line 1 at assignment"
        )
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT SELECT ON u TO w");
    ok(&mut s, "SET ROLE w");
    // a bigint count assigned to an int column takes the column's type
    ok(&mut s, "INSERT INTO p VALUES (2, 0)");
    ok(&mut s, "RESET ROLE");
    assert_eq!(rows(&mut s, "SELECT * FROM p"), "2|3\n");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A value assigned to a NEW column takes the column's type, through its
/// text when there is no direct conversion.
#[test]
fn a_new_column_takes_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (a int, b int, c numeric(5,1), d text)",
        "CREATE FUNCTION b2() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN NEW.b := '7'::text; NEW.c := 1.26; NEW.d := 42; RETURN NEW; END $$",
        "CREATE TRIGGER b2t BEFORE INSERT ON t2 FOR EACH ROW EXECUTE FUNCTION b2()",
        "INSERT INTO t2 VALUES (1, 0, 0, '')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT * FROM t2"), "1|7|1.3|42\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
