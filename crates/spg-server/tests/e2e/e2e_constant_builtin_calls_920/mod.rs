//! 9.2.0 — a call of a built-in over constants whose types no form takes is
//! refused when the statement is analysed: by PREPARE and by Parse, with
//! PostgreSQL 18.6's message, hint and position. What an older release
//! stored or logged with such a call keeps answering.

mod body_calls;
mod body_scope;
mod deferred_reading;
mod missing_relation;
mod own_calls;
mod public_off_path;
mod view_defaults;
mod written_before;

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_error_position_900::{at, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};

const HINT: &str = "No function matches the given name and argument types. You might need to \
                    add explicit type casts.";

#[test]
fn prepare_and_parse_refuse_it_in_place() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ej (x text, n int)");
    for (sql, call, token) in [
        (
            "SELECT upper(now()) FROM ej",
            "upper(timestamp with time zone)",
            "upper",
        ),
        ("SELECT abs('q'::text) FROM ej", "abs(text)", "abs"),
        (
            "SELECT 1 FROM ej WHERE abs('q'::text) > 0",
            "abs(text)",
            "abs",
        ),
        (
            "SELECT substr(1, 2) FROM ej",
            "substr(integer, integer)",
            "substr",
        ),
        // not the earlier call of that name, which a form takes
        (
            "SELECT abs(1), abs('q'::text) FROM ej",
            "abs(text)",
            "abs('q'",
        ),
    ] {
        let want = |sql: &str| {
            [
                (b'C', "42883".to_string()),
                (b'M', format!("function {call} does not exist")),
                (b'H', HINT.to_string()),
                (b'P', at(sql, token)),
            ]
        };
        let mut parse = vec![0];
        parse.extend_from_slice(sql.as_bytes());
        parse.extend_from_slice(&[0, 0, 0]);
        send_msg(&mut s, b'P', &parse);
        send_msg(&mut s, b'S', &[]);
        let parsed = read_until_ready(&mut s);
        let prepare = format!("PREPARE p1 AS {sql}");
        let prepared = query(&mut s, &prepare);
        for (sql, msgs) in [(sql, parsed), (prepare.as_str(), prepared)] {
            let e = (msgs.iter().find(|m| m.ty == b'E')).unwrap_or_else(|| panic!("{sql}: ran"));
            for (code, value) in want(sql) {
                assert_eq!(field(&e.body, code), Some(value), "{sql}: {}", code as char);
            }
        }
    }
}

#[test]
fn an_insert_points_at_the_value_refused() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ej (a text, b text)");
    ok(&mut s, "CREATE TABLE vt (a int, w text)");
    // an earlier call of the name, in a WITH query or a merge's source, is counted
    for (sql, call, token) in [
        (
            "INSERT INTO ej VALUES (abs(1), abs('q'::text))",
            "abs(text)",
            "abs('q'",
        ),
        (
            "WITH q AS (SELECT length('x')) INSERT INTO ej VALUES (length(7))",
            "length(integer)",
            "length(7)",
        ),
        (
            "MERGE INTO vt USING (SELECT length('ab') AS a) s ON vt.a = s.a \
             WHEN MATCHED THEN UPDATE SET w = length(7)",
            "length(integer)",
            "length(7)",
        ),
        (
            "WITH q AS (SELECT length('x')) MERGE INTO vt USING (SELECT 1 AS a) s \
             ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = length(7)",
            "length(integer)",
            "length(7)",
        ),
    ] {
        let (code, message, position) = crate::e2e_error_position_900::refused(&mut s, sql);
        let gone = format!("function {call} does not exist");
        assert_eq!((code.as_str(), message.as_str()), ("42883", gone.as_str()));
        assert_eq!(position, Some(at(sql, token)), "{sql}");
    }
}

#[test]
fn a_function_body_points_at_the_call_refused() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    // PostgreSQL 18.6 answers 59 and 72
    for (sql, position) in [
        (
            "CREATE FUNCTION f_r157a() RETURNS int LANGUAGE sql RETURN length(7)",
            "59",
        ),
        (
            "CREATE FUNCTION f_r157b() RETURNS int LANGUAGE sql \
             BEGIN ATOMIC SELECT length(7); END",
            "72",
        ),
    ] {
        let (code, message, got) = crate::e2e_error_position_900::refused(&mut s, sql);
        let gone = "function length(integer) does not exist";
        assert_eq!((code.as_str(), message.as_str()), ("42883", gone), "{sql}");
        assert_eq!(got.as_deref(), Some(position), "{sql}");
        assert_eq!(at(sql, "length"), position);
    }
}

/// The fixture is the log 9.1.0 left, with `SPG_WAL_ROW_REDO=0`, when killed
/// after:
///
/// ```text
///   CREATE TABLE ej (x text)
///   CREATE TABLE keep (a int PRIMARY KEY, b text DEFAULT upper(1),
///                      CHECK (a > 0 OR upper(now()) = 'x'))
///   INSERT INTO keep SELECT 1, 'one' WHERE NOT EXISTS (SELECT length(1) FROM ej)
///   INSERT INTO keep (a, b) VALUES (2, 'two')
///   CREATE TABLE made AS SELECT length(1) AS n, x FROM ej
///   CREATE VIEW ov AS SELECT length(1) AS n, x FROM ej
///   CREATE FUNCTION of_sql() RETURNS bigint LANGUAGE sql AS
///     'SELECT count(*) FROM ej WHERE upper(now()) = ''x'''
///   CREATE FUNCTION of_pl() RETURNS int LANGUAGE plpgsql AS $$ DECLARE c int;
///     BEGIN SELECT count(*) INTO c FROM ej WHERE lower(true) = 'x'; RETURN c + 7; END $$
///   UPDATE keep SET b = 'uno'
///     WHERE a = 1 AND NOT EXISTS (SELECT 1 FROM ej WHERE lower(true) = 'x')
///   INSERT INTO keep SELECT 3, of_pl()::text
/// ```
///
/// 9.1.0 answered `keep` 1|uno, 2|two, 3|7, no row of `made` or `ov`, and
/// `SELECT of_sql(), of_pl()` 0|7.
#[test]
fn what_an_older_release_logged_and_stored_with_it_still_answers() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-constant-calls");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            rows(s, "SELECT a || '=' || b FROM keep ORDER BY a"),
            "1=uno\n2=two\n3=7\n"
        );
        assert_eq!(rows(s, "SELECT count(*) FROM made"), "0\n");
        assert_eq!(rows(s, "SELECT count(*) FROM ov"), "0\n");
        assert_eq!(rows(s, "SELECT n, x FROM ov"), "");
        assert_eq!(rows(s, "SELECT of_sql() || '|' || of_pl()"), "0|7\n");
        ok(s, "PREPARE pv AS SELECT n FROM ov");
        assert_eq!(rows(s, "EXECUTE pv"), "");
        ok(s, "BEGIN");
        ok(s, "DECLARE cv CURSOR FOR SELECT n FROM ov");
        ok(s, "DECLARE cw CURSOR FOR SELECT * FROM ov");
        assert_eq!(rows(s, "FETCH ALL FROM cv"), "");
        assert_eq!(rows(s, "FETCH ALL FROM cw"), "");
        ok(s, "ROLLBACK");
        // over a row the call is run, which 9.1.0 refused as well
        ok(s, "BEGIN");
        ok(s, "INSERT INTO ej VALUES ('here')");
        for sql in [
            "SELECT n, x FROM ov",
            "DECLARE cu CURSOR FOR SELECT x FROM ov",
        ] {
            ok(s, "SAVEPOINT sp");
            let e = err(s, sql);
            let gone = "function length(integer) does not exist";
            assert!(e.contains("42883") && e.contains(gone), "{sql}: {e}");
            ok(s, "ROLLBACK TO sp");
        }
        ok(s, "ROLLBACK");
        // the same text, new
        for sql in [
            "SELECT length(1) AS n, x FROM ej",
            "CREATE VIEW nv AS SELECT length(1) AS n, x FROM ej",
            "CREATE TABLE nt AS SELECT length(1) AS n, x FROM ej",
        ] {
            let e = err(s, sql);
            let gone = "function length(integer) does not exist";
            assert!(e.contains("42883") && e.contains(gone), "{sql}: {e}");
        }
        let e = err(
            s,
            "CREATE FUNCTION nf() RETURNS bigint LANGUAGE sql AS \
             'SELECT count(*) FROM ej WHERE upper(now()) = ''x'''",
        );
        let gone = "function upper(timestamp with time zone) does not exist";
        assert!(e.contains("42883") && e.contains(gone), "{e}");
    });
    drop(crate::common::ChildGuard(child));
}

/// The fixture is the log 9.1.0 left when killed after:
///
/// ```text
///   CREATE TABLE t(a int)
///   CREATE TABLE log(w text)
///   CREATE RULE r AS ON INSERT TO t DO ALSO INSERT INTO log VALUES (cash_words(7))
///   INSERT INTO t VALUES (1)
///   CREATE TABLE bt(a int)
///   CREATE VIEW v AS SELECT a FROM bt
///   CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
///     INSERT INTO log VALUES (cash_words(7)); RETURN NEW; END $$
///   CREATE TRIGGER tr INSTEAD OF INSERT ON v FOR EACH ROW EXECUTE FUNCTION tf()
///   INSERT INTO v VALUES (1)
///   CREATE TABLE d(a int, b text DEFAULT cash_words(7) || random()::text)
///   INSERT INTO d(a) SELECT (random()*10)::int
///   CREATE VIEW tv AS SELECT a, cash_words(7) AS w FROM t
/// ```
#[test]
fn a_rule_a_trigger_and_a_default_an_older_release_stored_keep_running() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-stored-calls");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let runs = std::cell::Cell::new(1);
    let child = across_restarts(&dir, child, |s| {
        let logged = |s: &mut _, n: i32| {
            let all = rows(s, "SELECT w, count(*) FROM log GROUP BY w");
            assert_eq!(all, format!("Seven dollars and zero cents|{n}\n"));
        };
        let n = runs.get();
        logged(s, 2 * n);
        ok(s, "INSERT INTO t VALUES (2)");
        ok(s, "INSERT INTO v VALUES (2)");
        ok(s, "INSERT INTO d(a) SELECT (random()*10)::int");
        runs.set(n + 1);
        logged(s, 2 * n + 2);
        let drawn = "SELECT count(*) FROM d WHERE b LIKE 'Seven dollars and zero cents0%'";
        assert_eq!(rows(s, drawn), format!("{}\n", n + 1));
        // the statement's own call is refused beside the default's
        for sql in [
            "INSERT INTO d(a) SELECT length(cash_words(7)) + (random()*10)::int",
            "CREATE RULE n1 AS ON INSERT TO bt DO ALSO INSERT INTO log VALUES (cash_words(7))",
            "CREATE RULE n2 AS ON INSERT TO bt DO ALSO UPDATE log SET w = (SELECT cash_words(7))",
            "CREATE RULE n3 AS ON DELETE TO bt WHERE cash_words(7) = 'x' DO INSTEAD NOTHING",
        ] {
            let e = err(s, sql);
            let gone = "function cash_words(integer) does not exist";
            assert!(e.contains("42883") && e.contains(gone), "{sql}: {e}");
        }
        // a body is read when it runs
        ok(s, "BEGIN");
        ok(
            s,
            "CREATE FUNCTION nf() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN INSERT INTO log VALUES (cash_words(7)); RETURN NEW; END $$",
        );
        ok(
            s,
            "CREATE TRIGGER nt AFTER INSERT ON bt FOR EACH ROW EXECUTE FUNCTION nf()",
        );
        let e = err(s, "INSERT INTO bt VALUES (1)");
        assert!(e.contains("42883"), "{e}");
        ok(s, "ROLLBACK");
        logged(s, 2 * n + 2);
        // the cursor is on the row beneath the view
        ok(s, "BEGIN");
        ok(s, "DECLARE cu CURSOR FOR SELECT a, w FROM tv WHERE a = 1");
        assert_eq!(rows(s, "FETCH cu"), "1|Seven dollars and zero cents\n");
        ok(s, "UPDATE t SET a = 10 WHERE CURRENT OF cu");
        let moved = "SELECT a, w FROM tv WHERE a IN (1, 10)";
        assert_eq!(rows(s, moved), "10|Seven dollars and zero cents\n");
        ok(s, "ROLLBACK");
    });
    drop(crate::common::ChildGuard(child));
}

/// The fixture is the log 9.1.0 left, with `SPG_WAL_ROW_REDO=0`, when killed
/// after:
///
/// ```text
///   CREATE TABLE pt(a int, b text DEFAULT cash_words(7) || random()::text)
///     PARTITION BY RANGE (a)
///   CREATE TABLE p1 PARTITION OF pt FOR VALUES FROM (0) TO (100)
///   INSERT INTO pt(a) VALUES (1)
///   CREATE DOMAIN dm AS text DEFAULT cash_words(7) CHECK (cash_words(7) <> 'x')
///   CREATE TABLE dt(a int, b dm)
///   INSERT INTO dt(a) VALUES (1)
///   CREATE TABLE tk(a int, w text)
///   CREATE RULE rk AS ON UPDATE TO tk WHERE cash_words(7) = 'x' DO INSTEAD NOTHING
///   INSERT INTO tk VALUES (1, 'a')
///   UPDATE tk SET w = 'b'
/// ```
#[test]
fn a_partitioned_table_a_domain_and_a_condition_an_older_release_stored_keep_running() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-stored-defaults");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let child = across_restarts(&dir, child, |s| {
        let worded = "Seven dollars and zero cents";
        let parted = "SELECT a, left(b, 28) FROM pt ORDER BY a";
        assert_eq!(rows(s, parted), format!("1|{worded}\n"));
        assert_eq!(rows(s, "SELECT * FROM dt"), format!("1|{worded}\n"));
        assert_eq!(rows(s, "SELECT * FROM tk"), "1|b\n");
        ok(s, "BEGIN");
        ok(s, "INSERT INTO pt(a) VALUES (2)");
        ok(s, "INSERT INTO pt VALUES (3, DEFAULT)");
        let all = format!("1|{worded}\n2|{worded}\n3|{worded}\n");
        assert_eq!(rows(s, parted), all);
        ok(s, "INSERT INTO dt(a) SELECT 2");
        assert_eq!(
            rows(s, "SELECT * FROM dt ORDER BY a"),
            format!("1|{worded}\n2|{worded}\n")
        );
        ok(s, "UPDATE tk SET w = 'c'");
        assert_eq!(rows(s, "SELECT * FROM tk"), "1|c\n");
        ok(s, "ROLLBACK");
        let e = err(s, "INSERT INTO pt VALUES (4, cash_words(7))");
        assert!(e.contains("42883"), "{e}");
    });
    drop(crate::common::ChildGuard(child));
}

/// The fixture is the log 9.1.0 left, with `SPG_WAL_ROW_REDO=0`, when killed
/// after:
///
/// ```text
///   CREATE TABLE vt (a int PRIMARY KEY, w text)
///   INSERT INTO vt VALUES (1, 'one'), (2, 'two')
///   MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a
///     WHEN MATCHED THEN UPDATE SET w = cash_words(7)
///   MERGE INTO vt USING (SELECT 3 AS a) s ON vt.a = s.a
///     WHEN NOT MATCHED THEN INSERT VALUES (s.a, cash_words(7))
///   MERGE INTO vt USING (SELECT 2 AS a) s ON vt.a = s.a
///     WHEN MATCHED AND cash_words(7) <> '' THEN UPDATE SET w = 'kept'
/// ```
///
/// 9.1.0 answered `vt` 1|Seven dollars and zero cents, 2|kept,
/// 3|Seven dollars and zero cents.
#[test]
fn a_merge_an_older_release_logged_with_it_replays() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-merge-calls");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            rows(s, "SELECT a || '|' || w FROM vt ORDER BY a"),
            "1|Seven dollars and zero cents\n2|kept\n3|Seven dollars and zero cents\n"
        );
        assert_eq!(rows(s, "SELECT count(*) FROM spg_wal_quarantine"), "0\n");
        let e = err(
            s,
            "MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a \
             WHEN MATCHED THEN UPDATE SET w = cash_words(7)",
        );
        assert!(e.contains("42883"), "{e}");
    });
    drop(crate::common::ChildGuard(child));
}
