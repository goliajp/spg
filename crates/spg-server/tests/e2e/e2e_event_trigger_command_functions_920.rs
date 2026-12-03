//! 9.2.0 — what an event trigger's function can ask about its command, as
//! on PostgreSQL 18.6: `pg_event_trigger_ddl_commands()` lists what the
//! command made or changed, `pg_event_trigger_dropped_objects()` what it
//! dropped while `sql_drop` fires, and the two `table_rewrite` functions name
//! the table about to be written out again and why. SPG refused all four
//! inside an event trigger as it does outside one.

use std::net::TcpStream;

use crate::e2e_collations_920::notices;
use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

mod cases;
mod fixes;
use cases::{DROPPED, MADE, REWRITTEN, SETUP};

fn set_up(s: &mut TcpStream) {
    for sql in SETUP {
        ok(s, sql);
    }
}

/// Run each command and compare what the triggers raised.
fn run_all(s: &mut TcpStream, commands: &[(&str, &[&str])]) {
    let mut wrong = Vec::new();
    for (sql, raised) in commands {
        let lines: Vec<String> = notices(s, sql)
            .into_iter()
            .map(|(m, _)| m)
            .filter(|m| !m.starts_with("drop cascades") && !m.ends_with("skipping"))
            .filter(|m| !m.contains("\"wal_level\""))
            .collect();
        if lines != *raised {
            wrong.push(format!("{sql}\n  got  {lines:#?}\n  want {raised:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn ddl_command_end_lists_what_a_command_made() {
    let (mut child, mut s) = start(&unique_dir());
    set_up(&mut s);
    run_all(&mut s, MADE);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn sql_drop_lists_what_a_command_dropped() {
    let (mut child, mut s) = start(&unique_dir());
    set_up(&mut s);
    run_all(&mut s, DROPPED);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn table_rewrite_names_the_table_and_the_reason() {
    let (mut child, mut s) = start(&unique_dir());
    set_up(&mut s);
    run_all(&mut s, REWRITTEN);
    // a command its checks refuse rewrites nothing; one whose rows do not
    // convert is refused as it does
    ok(&mut s, "CREATE TABLE w (a text, b int)");
    ok(&mut s, "INSERT INTO w VALUES ('x', 1)");
    for (sql, error) in [
        (
            "ALTER TABLE w ALTER b TYPE bigint, DROP COLUMN nosuch",
            "42703 column \"nosuch\" of relation \"w\" does not exist",
        ),
        (
            "ALTER TABLE w ALTER b TYPE bigint, ADD PRIMARY KEY (a), ADD PRIMARY KEY (b)",
            "42P16 multiple primary keys for table \"w\" are not allowed",
        ),
        (
            "ALTER TABLE w ALTER a TYPE int USING a::int",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, error);
    }
    // what raises while it fires stops the command
    ok(
        &mut s,
        "CREATE FUNCTION no_rewrite() RETURNS event_trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'no, %', pg_event_trigger_table_rewrite_reason(); END $$",
    );
    ok(
        &mut s,
        "CREATE EVENT TRIGGER e0 ON table_rewrite EXECUTE FUNCTION no_rewrite()",
    );
    let (e, _) = err_detail(&mut s, "ALTER TABLE w ALTER b TYPE bigint");
    assert_eq!(e, "P0001 no, 4");
    assert_eq!(one(&mut s, "SELECT pg_typeof(b), b FROM w"), "integer|1");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn outside_their_event_the_four_are_refused() {
    let (mut child, mut s) = start(&unique_dir());
    let within = [
        ("ddl_commands", "an event trigger function"),
        ("dropped_objects", "a sql_drop event trigger function"),
        (
            "table_rewrite_oid",
            "a table_rewrite event trigger function",
        ),
        (
            "table_rewrite_reason",
            "a table_rewrite event trigger function",
        ),
    ];
    for (f, place) in within {
        for sql in [
            format!("SELECT pg_event_trigger_{f}()"),
            format!("SELECT * FROM pg_event_trigger_{f}()"),
        ] {
            let want = format!("39P03 pg_event_trigger_{f}() can only be called in {place}");
            assert_eq!(err_detail(&mut s, &sql).0, want, "{sql}");
        }
    }
    // inside an event trigger of another event too, and the command is undone
    for (f, place) in &within[1..] {
        ok(
            &mut s,
            &format!(
                "CREATE FUNCTION ask() RETURNS event_trigger LANGUAGE plpgsql AS \
                 $$ BEGIN PERFORM pg_event_trigger_{f}(); END $$"
            ),
        );
        ok(
            &mut s,
            "CREATE EVENT TRIGGER e ON ddl_command_end EXECUTE FUNCTION ask()",
        );
        let want = format!("39P03 pg_event_trigger_{f}() can only be called in {place}");
        assert_eq!(err_detail(&mut s, "CREATE TABLE t (a int)").0, want);
        assert_eq!(one(&mut s, "SELECT to_regclass('t') IS NULL"), "t");
        ok(&mut s, "DROP EVENT TRIGGER e");
        ok(&mut s, "DROP FUNCTION ask()");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The tags an event can have, as PostgreSQL 18.6 checks them.
#[test]
fn a_trigger_names_only_tags_its_event_has() {
    let (mut child, mut s) = start(&unique_dir());
    ok(
        &mut s,
        "CREATE FUNCTION f() RETURNS event_trigger LANGUAGE plpgsql AS 'BEGIN END'",
    );
    for (event, tag, taken) in [
        ("ddl_command_end", "SELECT INTO", true),
        ("ddl_command_end", "REINDEX", true),
        ("ddl_command_end", "REASSIGN OWNED", false),
        ("sql_drop", "CREATE TABLE", true),
        ("table_rewrite", "ALTER TYPE", true),
        ("table_rewrite", "CREATE TABLE", false),
    ] {
        let sql =
            format!("CREATE EVENT TRIGGER e ON {event} WHEN TAG IN ('{tag}') EXECUTE FUNCTION f()");
        if taken {
            ok(&mut s, &sql);
            ok(&mut s, "DROP EVENT TRIGGER e");
        } else {
            let want = format!("0A000 event triggers are not supported for {tag}");
            assert_eq!(err_detail(&mut s, &sql).0, want);
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What a body raises and what its statements raise come in turn.
#[test]
fn notices_come_in_the_order_they_are_raised() {
    let (mut child, mut s) = start(&unique_dir());
    let raised = notices(
        &mut s,
        "DO $$ BEGIN RAISE NOTICE 'a'; CREATE TABLE t (a int); \
         CREATE TABLE IF NOT EXISTS t (a int); RAISE NOTICE 'b'; END $$",
    );
    let raised: Vec<String> = raised.into_iter().map(|(m, _)| m).collect();
    assert_eq!(
        raised,
        ["a", "relation \"t\" already exists, skipping", "b"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Rows an event trigger writes belong to its command: kept, rolled back
/// and lost with it, in any database and for commands within a routine or
/// within another trigger.
#[test]
fn what_a_trigger_records_goes_with_its_command() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE DATABASE other");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut other = login(&addr, Some("other")).unwrap();
    for s in [&mut s, &mut other] {
        for sql in [
            "CREATE TABLE log (n serial, line text)",
            "CREATE TABLE kept (a int)",
            "CREATE FUNCTION record() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN \
             IF tg_tag = 'CREATE VIEW' THEN CREATE INDEX kept_a ON kept (a); END IF; \
             INSERT INTO log (line) SELECT command_tag || ' ' || object_identity \
             FROM pg_event_trigger_ddl_commands(); END $$",
            "CREATE FUNCTION record_drop() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log (line) SELECT tg_tag || ' ' || object_identity \
             FROM pg_event_trigger_dropped_objects() WHERE original; END $$",
            "CREATE EVENT TRIGGER r ON ddl_command_end EXECUTE FUNCTION record()",
            "CREATE EVENT TRIGGER rd ON sql_drop EXECUTE FUNCTION record_drop()",
            "BEGIN",
            "CREATE TABLE undone (a int)",
        ] {
            ok(s, sql);
        }
        assert_eq!(
            one(s, "SELECT line FROM log ORDER BY n"),
            "CREATE TABLE public.undone"
        );
        ok(s, "ROLLBACK");
        // nothing is left of a command that fails, its triggers' rows included
        err_detail(s, "CREATE TABLE kept (a int)");
        err_detail(s, "ALTER TABLE kept ADD b int, ADD CHECK (nosuch > 1)");
        assert_eq!(one(s, "SELECT count(*) FROM log"), "0");
        for sql in [
            "BEGIN",
            "CREATE TABLE t (a int)",
            "COMMIT",
            "DO $$ BEGIN CREATE TABLE u (a int); DROP TABLE u, t; END $$",
            "CREATE VIEW v AS SELECT 1 AS a",
        ] {
            ok(s, sql);
        }
        assert_eq!(
            ok(s, "SELECT line FROM log ORDER BY n"),
            [
                "CREATE TABLE public.t",
                "CREATE TABLE public.u",
                "DROP TABLE public.t",
                "DROP TABLE public.u",
                "CREATE INDEX public.kept_a",
                "CREATE VIEW public.v",
            ]
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
