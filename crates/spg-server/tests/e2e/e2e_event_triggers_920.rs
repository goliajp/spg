//! 9.2.0 — event triggers, as on PostgreSQL 18.6. `CREATE EVENT TRIGGER`
//! makes one that fires around the DDL a session runs: `ddl_command_start`
//! before the command, `table_rewrite` before one that rewrites a table,
//! `sql_drop` and `ddl_command_end` after it, with `tg_event` and `tg_tag`
//! set, and only for the tags a `WHEN TAG IN` names. A function that
//! raises fails the command, which then has not happened. ALTER disables,
//! enables and renames one, DROP removes it, the function it calls cannot
//! be dropped without it, and `pg_event_trigger` lists them. SPG accepted
//! CREATE and fired nothing.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_event_trigger_fires_around_ddl() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE log (tag text, ev text)",
        "CREATE FUNCTION log_ddl() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO log VALUES (tg_tag, tg_event); END $$",
        "CREATE EVENT TRIGGER et1 ON ddl_command_end EXECUTE FUNCTION log_ddl()",
        "CREATE EVENT TRIGGER et2 ON ddl_command_start WHEN TAG IN ('create table') \
         EXECUTE PROCEDURE log_ddl()",
        "CREATE EVENT TRIGGER et3 ON sql_drop EXECUTE FUNCTION log_ddl()",
        "CREATE EVENT TRIGGER et4 ON table_rewrite EXECUTE FUNCTION log_ddl()",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "SELECT evtname, evtevent, evtfoid::regproc, evtenabled, evttags \
                 FROM pg_event_trigger ORDER BY evtname"
            ),
            [
                "et1|ddl_command_end|log_ddl|O|NULL",
                "et2|ddl_command_start|log_ddl|O|{\"CREATE TABLE\"}",
                "et3|sql_drop|log_ddl|O|NULL",
                "et4|table_rewrite|log_ddl|O|NULL"
            ]
        );
    });
    let mut s = reconnect(&dir);
    for sql in [
        "TRUNCATE log",
        "CREATE TABLE t1 (a int)",
        "ALTER TABLE t1 ALTER COLUMN a TYPE bigint",
        "CREATE VIEW v1 AS SELECT 1",
        "DROP TABLE t1",
        "INSERT INTO log VALUES ('-', '-')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT tag || ' ' || ev FROM log"),
        [
            "CREATE TABLE ddl_command_start",
            "CREATE TABLE ddl_command_end",
            "ALTER TABLE table_rewrite",
            "ALTER TABLE ddl_command_end",
            "CREATE VIEW ddl_command_end",
            "DROP TABLE sql_drop",
            "DROP TABLE ddl_command_end",
            "- -"
        ]
    );
    // disabled, it stays quiet; renamed and enabled again, it fires
    ok(&mut s, "TRUNCATE log");
    ok(&mut s, "ALTER EVENT TRIGGER et1 DISABLE");
    ok(&mut s, "CREATE TABLE t2 (a int)");
    ok(&mut s, "ALTER EVENT TRIGGER et1 RENAME TO et0");
    ok(&mut s, "ALTER EVENT TRIGGER et0 ENABLE ALWAYS");
    ok(&mut s, "CREATE INDEX t2a ON t2 (a)");
    assert_eq!(
        ok(&mut s, "SELECT tag || ' ' || ev FROM log"),
        [
            "CREATE TABLE ddl_command_start",
            "CREATE INDEX ddl_command_end"
        ]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT evtenabled FROM pg_event_trigger WHERE evtname = 'et0'"
        ),
        "A"
    );
    let (e, detail) = err_detail(&mut s, "DROP FUNCTION log_ddl()");
    assert_eq!(
        e,
        "2BP01 cannot drop function log_ddl() because other objects depend on it"
    );
    assert_eq!(
        detail,
        "event trigger et0 depends on function log_ddl()\n\
         event trigger et2 depends on function log_ddl()\n\
         event trigger et3 depends on function log_ddl()\n\
         event trigger et4 depends on function log_ddl()"
    );
    ok(&mut s, "DROP EVENT TRIGGER et0");
    let (e, _) = err_detail(&mut s, "DROP EVENT TRIGGER et0");
    assert_eq!(e, "42704 event trigger \"et0\" does not exist");
    assert_eq!(
        notices(&mut s, "DROP EVENT TRIGGER IF EXISTS et0"),
        [(
            String::from("event trigger \"et0\" does not exist, skipping"),
            String::new()
        )]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A function that raises fails the command, which then has not run.
#[test]
fn an_event_trigger_that_raises_fails_the_command() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION no_ddl() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
         BEGIN RAISE EXCEPTION 'no ddl: %', tg_tag; END $$",
        "CREATE EVENT TRIGGER guard ON ddl_command_end EXECUTE FUNCTION no_ddl()",
    ] {
        ok(&mut s, sql);
    }
    let r = refused(&mut s, "CREATE TABLE t4 (a int)");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("P0001", "no ddl: CREATE TABLE")
    );
    assert_eq!(one(&mut s, "SELECT to_regclass('t4') IS NULL"), "t");
    ok(&mut s, "DROP EVENT TRIGGER guard");
    ok(&mut s, "CREATE TABLE t4 (a int)");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What `CREATE EVENT TRIGGER` refuses, as PostgreSQL 18.6 does.
#[test]
fn an_event_trigger_is_refused_as_pg_refuses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION la() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN END $$",
        "CREATE FUNCTION notet() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE EVENT TRIGGER et1 ON ddl_command_end EXECUTE FUNCTION la()",
        "CREATE ROLE plain LOGIN",
    ] {
        ok(&mut s, sql);
    }
    for (sql, code, message) in [
        (
            "CREATE EVENT TRIGGER et1 ON ddl_command_end EXECUTE FUNCTION la()",
            "42710",
            "event trigger \"et1\" already exists",
        ),
        (
            "CREATE EVENT TRIGGER x ON nosuch EXECUTE FUNCTION la()",
            "42601",
            "unrecognized event name \"nosuch\"",
        ),
        (
            "CREATE EVENT TRIGGER x ON ddl_command_end EXECUTE FUNCTION notet()",
            "42P17",
            "function notet must return type event_trigger",
        ),
        (
            "CREATE EVENT TRIGGER x ON ddl_command_end EXECUTE FUNCTION nosuch()",
            "42883",
            "function nosuch() does not exist",
        ),
        (
            "CREATE EVENT TRIGGER x ON ddl_command_end WHEN TAG IN ('CREATE DATABASE') \
             EXECUTE FUNCTION la()",
            "0A000",
            "event triggers are not supported for CREATE DATABASE",
        ),
        (
            "CREATE EVENT TRIGGER x ON ddl_command_end WHEN TAG IN ('FOO') EXECUTE FUNCTION la()",
            "42601",
            "filter value \"FOO\" not recognized for filter variable \"tag\"",
        ),
        (
            "CREATE FUNCTION sqlet() RETURNS event_trigger LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type event_trigger",
        ),
        (
            "CREATE FUNCTION sqlt() RETURNS trigger LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type trigger",
        ),
        (
            "ALTER EVENT TRIGGER nosuch DISABLE",
            "42704",
            "event trigger \"nosuch\" does not exist",
        ),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.1.as_str()), (code, message), "{sql}");
    }
    ok(&mut s, "SET ROLE plain");
    let r = refused(
        &mut s,
        "CREATE EVENT TRIGGER x ON ddl_command_end EXECUTE FUNCTION la()",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42501", "permission denied to create event trigger \"x\"")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
