//! 9.2.0 — a built-in called with argument types none of its forms takes
//! is refused before any row is read: over an empty table `abs(text)`,
//! `upper(timestamptz)`, `date_trunc(text, text)` and `length(integer)`
//! answered nothing where PostgreSQL 18.6 raises 42883, and only a row
//! made SPG refuse them. A user function of that name is called instead.
//! Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_builtin_call_no_form_takes_is_refused_over_no_rows() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE fe (t text, z timestamptz, i int)")
        .unwrap();
    for (sql, want) in [
        ("SELECT abs(t) FROM fe", "function abs(text) does not exist"),
        (
            "SELECT upper(z) FROM fe",
            "function upper(timestamp with time zone) does not exist",
        ),
        (
            "SELECT date_trunc(t, t) FROM fe",
            "function date_trunc(text, text) does not exist",
        ),
        (
            "SELECT length(i) FROM fe",
            "function length(integer) does not exist",
        ),
        (
            "SELECT t FROM fe WHERE abs(t) > 0",
            "function abs(text) does not exist",
        ),
        (
            "SELECT sum(abs(t)) FROM fe",
            "function abs(text) does not exist",
        ),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
    // forms that exist, and an untyped literal, answer as before
    let rows = db
        .query("SELECT abs('5'), upper('x'), length(t), date_trunc('day', z) FROM fe")
        .unwrap();
    assert_eq!(rows.len(), 0);
    db.execute("CREATE FUNCTION abs(x text) RETURNS int LANGUAGE sql AS 'select 1'")
        .unwrap();
    db.execute("INSERT INTO fe (t) VALUES ('a')").unwrap();
    assert_eq!(
        db.query("SELECT abs(t) FROM fe").unwrap()[0][0],
        Value::Int(1)
    );
}

/// `x AT TIME ZONE z` is `pg_catalog.timezone(z, x)`, refused for a text,
/// varchar or integer `x` and an integer zone, rows or none; a date reads
/// as timestamptz. Expected values are PostgreSQL 18.6's.
#[test]
fn at_time_zone_refuses_a_value_no_form_takes() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE az (t text, i int, d date, z timestamptz, v varchar)")
        .unwrap();
    for (sql, want) in [
        ("SELECT t AT TIME ZONE 'JST' FROM az", "(unknown, text)"),
        ("SELECT i AT TIME ZONE 'JST' FROM az", "(unknown, integer)"),
        (
            "SELECT v AT TIME ZONE 'JST' FROM az",
            "(unknown, character varying)",
        ),
        (
            "SELECT z AT TIME ZONE i FROM az",
            "(integer, timestamp with time zone)",
        ),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        let want = format!("function pg_catalog.timezone{want} does not exist");
        assert!(err.contains(&want), "{sql}: {err}");
    }
    db.execute("INSERT INTO az VALUES ('x', 1, '2020-01-01', '2020-01-01 00:00+00', 'y')")
        .unwrap();
    let err = db
        .query("SELECT t AT TIME ZONE 'JST' FROM az")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("function pg_catalog.timezone(unknown, text) does not exist"),
        "{err}"
    );
    let ok = db
        .query("SELECT (d AT TIME ZONE 'JST')::text FROM az")
        .unwrap();
    assert_eq!(ok[0][0], Value::text("2020-01-01 09:00:00"));
}
