//! 9.2.0 — in a PL/pgSQL trigger, the whole NEW and OLD are values, as on
//! PostgreSQL 18.6: `NEW::text`, `NEW IS NULL`, `coalesce(NEW, OLD)`,
//! `(NEW).id`, `r := NEW` into a record whose fields then read and change,
//! `RETURN coalesce(NEW, OLD)` and `RETURN ROW(…)`, and a WHEN condition
//! comparing `NEW` with `OLD` or `OLD.*` with `NEW.*`. Each was refused
//! with `column "new" does not exist`, or skipped the row.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn whole_row_new_and_old_in_a_trigger_body_and_its_when() {
    check(WHOLE_ROW);
}

#[test]
fn a_record_takes_the_whole_new_or_old() {
    check(RECEXPR);
}

#[test]
fn return_coalesce_new_old_keeps_the_row() {
    check(COALESCE_REC);
}

const WHOLE_ROW: &[(&str, &str)] = &[
    ("CREATE TABLE t (id int, v text)", "CREATE TABLE"),
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION lg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log VALUES (TG_NAME || ':' || (NEW).id || ':' || NEW::text); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER w1 AFTER UPDATE ON t FOR EACH ROW WHEN (NEW IS DISTINCT FROM OLD) EXECUTE FUNCTION lg()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER w2 AFTER UPDATE ON t FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) EXECUTE FUNCTION lg()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (1, 'a')", "INSERT 0 1"),
    ("UPDATE t SET v = 'a'", "UPDATE 1"),
    ("UPDATE t SET v = 'b'", "UPDATE 1"),
    ("SELECT msg FROM log ORDER BY 1", "w1:1:(1,b)\nw2:1:(1,b)"),
    (
        "CREATE FUNCTION rw() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN r := NEW; r.v := upper(r.v); RETURN r; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b1 BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION rw()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (2, 'x')", "INSERT 0 1"),
    (
        "CREATE FUNCTION rr() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN ROW(NEW.id * 10, NEW.v); END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b2 BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION rr()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (3, 'y')", "INSERT 0 1"),
    ("SELECT * FROM t ORDER BY id", "1|b\n2|X\n30|Y"),
];

const RECEXPR: &[(&str, &str)] = &[
    ("CREATE TABLE t (id int, v text)", "CREATE TABLE"),
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN INSERT INTO log VALUES (TG_OP || ' new_null=' || (NEW IS NULL) || ' old_null=' || (OLD IS NULL) || ' c=' || coalesce(coalesce(NEW, OLD)::text, '-')); r := coalesce(NEW, OLD); INSERT INTO log VALUES ('r=' || r::text || ' id=' || r.id); RETURN coalesce(NEW, OLD); END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b BEFORE INSERT OR UPDATE OR DELETE ON t FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (1, 'a')", "INSERT 0 1"),
    ("UPDATE t SET v = 'b'", "UPDATE 1"),
    ("DELETE FROM t", "DELETE 1"),
    (
        "SELECT msg FROM log",
        "INSERT new_null=false old_null=true c=(1,a)\nr=(1,a) id=1\nUPDATE new_null=false old_null=false c=(1,b)\nr=(1,b) id=1\nDELETE new_null=true old_null=false c=(1,b)\nr=(1,b) id=1",
    ),
    ("SELECT coalesce(NULL::t, ROW(2, 'x')::t)", "(2,x)"),
    ("SELECT coalesce(ROW(3, 'y')::t, NULL::t) IS NULL", "f"),
];

const COALESCE_REC: &[(&str, &str)] = &[
    ("CREATE TABLE t (id int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN coalesce(NEW, OLD); END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b BEFORE INSERT OR DELETE ON t FOR EACH ROW EXECUTE FUNCTION f()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (1)", "INSERT 0 1"),
    ("DELETE FROM t", "DELETE 1"),
];
