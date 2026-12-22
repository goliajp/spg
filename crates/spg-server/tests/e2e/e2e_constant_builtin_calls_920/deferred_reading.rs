//! A write a trigger's body puts off runs as the body it came from is
//! read: one of a body 9.1.0 stored as 9.1.0 ran it, one of a body made now
//! as a client's statement.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The fixture is the log 9.1.0 left when killed after:
///
/// ```text
///   CREATE TABLE log(w text)
///   CREATE TABLE bt(a int)
///   CREATE VIEW va AS SELECT a FROM bt
///   CREATE FUNCTION fa() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
///     INSERT INTO log VALUES ('x' COLLATE "de_DE.utf8"); RETURN NEW; END $$
///   CREATE TRIGGER ta INSTEAD OF INSERT ON va FOR EACH ROW EXECUTE FUNCTION fa()
///   INSERT INTO va VALUES (1)
///   CREATE VIEW vb AS SELECT a FROM bt
///   CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
///     INSERT INTO log VALUES ((('log'::regclass)::regtype)::text); RETURN NEW; END $$
///   CREATE TRIGGER tb INSTEAD OF INSERT ON vb FOR EACH ROW EXECUTE FUNCTION fb()
/// ```
///
/// 9.1.0 answered `log` x|1, live and from a copy of its log, then took
/// another `INSERT INTO va VALUES (2)` and refused `INSERT INTO vb VALUES
/// (2)` with 42883 `::regtype / ::regclass accepts TEXT (name) or integer
/// (oid), got regclass`.
#[test]
fn a_write_a_body_put_off_runs_as_that_body_is_read() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-deferred-reads");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let child = across_restarts(&dir, child, |s| {
        let logged = "SELECT w, count(*) FROM log GROUP BY w";
        assert_eq!(rows(s, logged), "x|1\n");
        ok(s, "BEGIN");
        ok(s, "INSERT INTO va VALUES (2)");
        assert_eq!(rows(s, logged), "x|2\n");
        ok(s, "ROLLBACK");
        let e = err(s, "INSERT INTO vb VALUES (2)");
        let older = "::regtype / ::regclass accepts TEXT (name) or integer (oid), got regclass";
        assert!(e.contains("42883") && e.contains(older), "{e}");
        // the same body, made now
        ok(s, "BEGIN");
        ok(s, "CREATE VIEW vc AS SELECT a FROM bt");
        ok(
            s,
            "CREATE FUNCTION fc() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log VALUES ('x' COLLATE \"de_DE.utf8\"); RETURN NEW; END $$",
        );
        ok(
            s,
            "CREATE TRIGGER tc INSTEAD OF INSERT ON vc FOR EACH ROW EXECUTE FUNCTION fc()",
        );
        let e = err(s, "INSERT INTO vc VALUES (2)");
        let unlisted = "collation \"de_DE.utf8\" for encoding \"UTF8\" does not exist";
        assert!(e.contains("42704") && e.contains(unlisted), "{e}");
        ok(s, "ROLLBACK");
        assert_eq!(rows(s, logged), "x|1\n");
    });
    drop(crate::common::ChildGuard(child));
}

/// PostgreSQL 18.6 refuses both with 42883; a table default is run as
/// stored, so this is what keeps text made now out of it.
#[test]
fn a_table_default_made_now_with_such_a_call_is_refused() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE da (a int)");
    for sql in [
        "CREATE TABLE d (a int, b text DEFAULT cash_words(7) || random()::text)",
        "ALTER TABLE da ADD COLUMN b text DEFAULT cash_words(7)",
    ] {
        let e = err(&mut s, sql);
        let gone = "function cash_words(integer) does not exist";
        assert!(e.contains("42883") && e.contains(gone), "{sql}: {e}");
    }
    assert_eq!(
        rows(&mut s, "SELECT count(*) FROM pg_class WHERE relname = 'd'"),
        "0\n"
    );
    ok(&mut s, "INSERT INTO da VALUES (1)");
    assert_eq!(rows(&mut s, "SELECT * FROM da"), "1\n");
}
