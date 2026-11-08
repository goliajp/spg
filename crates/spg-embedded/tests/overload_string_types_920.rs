//! 9.2.0 — user overloads that differ only between text and varchar are
//! told apart by the arguments' declared types, as PostgreSQL 18.6 does:
//! with `fy(text)` and `fy(varchar)` both declared, `fy('x'::varchar)` was
//! "not unique", and `fz(varchar_col, timestamptz_col)` found no overload
//! at all, because a value carries neither difference. Expected values are
//! PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn text(db: &mut Database, sql: &str) -> String {
    let row = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    row[0]
        .iter()
        .map(|v| match v {
            Value::Text(s) => s.to_string(),
            other => panic!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn an_overload_is_chosen_by_the_declared_string_type() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE FUNCTION fy(x text) RETURNS text LANGUAGE sql AS 'select ''text'''",
        "CREATE FUNCTION fy(x varchar) RETURNS text LANGUAGE sql AS 'select ''varchar'''",
        "CREATE FUNCTION fz(a text, b timestamptz) RETURNS text LANGUAGE sql AS 'select ''t-tz'''",
        "CREATE FUNCTION fz(a varchar, b timestamptz) RETURNS text LANGUAGE sql AS 'select ''v-tz'''",
        "CREATE FUNCTION upper(x text) RETURNS text LANGUAGE sql AS 'select ''mine'''",
        "CREATE TABLE fyt (v varchar(5), t text, c char(3), z timestamptz)",
        "INSERT INTO fyt VALUES ('a', 'b', 'c', '2020-01-01 00:00+00')",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    for (sql, want) in [
        ("SELECT fy('x'::varchar)", "varchar"),
        ("SELECT fy('x'::text)", "text"),
        ("SELECT fy('x')", "text"),
        ("SELECT fy(v), fy(t), fy(c) FROM fyt", "varchar|text|text"),
        ("SELECT fz(t, z), fz(v, z) FROM fyt", "t-tz|v-tz"),
        // pg_catalog comes first on the path: the built-in upper(text) runs
        ("SELECT upper(t) FROM fyt", "B"),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
}
