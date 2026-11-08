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
