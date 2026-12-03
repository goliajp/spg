//! 9.2.0 — a cast to a bare type name the search path does not reach finds
//! no type: with `search_path = s2`, `'a'::ty` reached public's enum and
//! `1::d` public's domain, because a name the path missed fell back to
//! itself, which is public's key. Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_cast_finds_no_type_off_the_path() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TYPE public.ty83 AS ENUM ('a')",
        "CREATE DOMAIN public.d83 AS int",
        "CREATE TABLE public.t83 (a int)",
        "SET search_path = s2",
    ] {
        db.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT 'a'::ty83", "type \"ty83\" does not exist"),
        ("SELECT 1::d83", "type \"d83\" does not exist"),
        ("SELECT CAST('a' AS ty83)", "type \"ty83\" does not exist"),
        ("SELECT NULL::t83", "type \"t83\" does not exist"),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
    // written with its schema it is reached, off the path or not
    let row = db
        .query("SELECT 'a'::public.ty83::text, (1::public.d83)::text")
        .unwrap();
    assert_eq!(row[0], [Value::text("a"), Value::text("1")]);
    // and a table's row type is reached along the path, as before
    db.execute("RESET search_path").unwrap();
    let row = db.query("SELECT (NULL::t83) IS NULL").unwrap();
    assert_eq!(row[0], [Value::Bool(true)]);
}
