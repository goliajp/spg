//! 9.2.0 — `pg_trigger_depth()` answered 0 everywhere. It is how many
//! triggers the running statement is nested in: 1 in a trigger body and in
//! the statements it runs, one more for each trigger those statements fire,
//! the same in a function a body calls, and 0 outside any trigger. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn trigger_depth_counts_nested_triggers() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE la (k int, d int)",
        "CREATE TABLE lb (k int, d int)",
        "CREATE TABLE lc (k int, d int)",
        "CREATE TABLE logt (tag text, d int)",
        "CREATE FUNCTION dep() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN RETURN pg_trigger_depth(); END $$",
        "CREATE FUNCTION ta() RETURNS trigger LANGUAGE plpgsql AS $$ \
         DECLARE x int; BEGIN x := dep(); \
         INSERT INTO logt VALUES ('a', pg_trigger_depth()); \
         INSERT INTO logt VALUES ('a-fn', dep()); INSERT INTO logt VALUES ('a-var', x); \
         INSERT INTO lb VALUES (new.k, 0); RETURN new; END $$",
        "CREATE FUNCTION tb() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO logt VALUES ('b', pg_trigger_depth()); \
         INSERT INTO lc VALUES (new.k, 0); RETURN new; END $$",
        "CREATE FUNCTION tc() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN new.d := pg_trigger_depth(); RETURN new; END $$",
        "CREATE FUNCTION ts() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO logt VALUES ('stmt', pg_trigger_depth()); RETURN NULL; END $$",
        "CREATE TRIGGER ta BEFORE INSERT ON la FOR EACH ROW EXECUTE FUNCTION ta()",
        "CREATE TRIGGER tb AFTER INSERT ON lb FOR EACH ROW EXECUTE FUNCTION tb()",
        "CREATE TRIGGER tc BEFORE INSERT ON lc FOR EACH ROW EXECUTE FUNCTION tc()",
        "CREATE TRIGGER ts AFTER INSERT ON la FOR EACH STATEMENT EXECUTE FUNCTION ts()",
        "INSERT INTO la VALUES (1, 0)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, expected) in [
        (
            "SELECT string_agg(tag || '=' || d, ',' ORDER BY tag) FROM logt",
            "a=1,a-fn=1,a-var=1,b=2,stmt=1",
        ),
        ("SELECT d FROM lc", "3"),
        ("SELECT pg_trigger_depth() || ',' || dep()", "0,0"),
    ] {
        assert_eq!(one(&mut s, sql), expected, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn trigger_depth_in_update_delete_and_instead_of_triggers() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (k int PRIMARY KEY, v int)",
        "CREATE TABLE lg (tag text, d int)",
        "CREATE FUNCTION f_bu() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN new.v := pg_trigger_depth() * 10; RETURN new; END $$",
        "CREATE FUNCTION f_au() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO lg VALUES ('au', pg_trigger_depth()); RETURN NULL; END $$",
        "CREATE FUNCTION f_bd() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO lg VALUES ('bd', pg_trigger_depth()); RETURN old; END $$",
        "CREATE FUNCTION f_tt() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO lg SELECT 'tt', pg_trigger_depth() FROM nt; RETURN NULL; END $$",
        "CREATE FUNCTION f_io() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO lg VALUES ('io', pg_trigger_depth()); \
         INSERT INTO t VALUES (new.k, new.v); RETURN new; END $$",
        "INSERT INTO t VALUES (1, 0), (2, 0)",
        "CREATE TRIGGER bu BEFORE UPDATE ON t FOR EACH ROW EXECUTE FUNCTION f_bu()",
        "CREATE TRIGGER au AFTER UPDATE ON t FOR EACH ROW EXECUTE FUNCTION f_au()",
        "CREATE TRIGGER bd BEFORE DELETE ON t FOR EACH ROW EXECUTE FUNCTION f_bd()",
        "CREATE TRIGGER tt AFTER UPDATE ON t REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION f_tt()",
        "CREATE VIEW vw AS SELECT * FROM t",
        "CREATE TRIGGER io INSTEAD OF INSERT ON vw FOR EACH ROW EXECUTE FUNCTION f_io()",
        "UPDATE t SET v = 1 WHERE k = 1",
        "DELETE FROM t WHERE k = 2",
        "INSERT INTO vw VALUES (5, 5)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, expected) in [
        (
            "SELECT string_agg(tag || '=' || d, ',' ORDER BY tag) FROM lg",
            "au=1,bd=1,io=1,tt=1",
        ),
        (
            "SELECT string_agg(k || ':' || v, ',' ORDER BY k) FROM t",
            "1:10,5:5",
        ),
    ] {
        assert_eq!(one(&mut s, sql), expected, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
