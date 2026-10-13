//! 9.2.0 — `CREATE CAST` and `DROP CAST` make and remove a cast, as on
//! PostgreSQL 18.6: an explicit cast of a value of the source type calls
//! the function (or goes through text, WITH INOUT), `pg_cast` lists it,
//! and a dump writes it back. A cast that is there already, or not there,
//! is refused by name; the function and the type it depends on refuse to
//! go without CASCADE. An enum with no cast to a type other than a string
//! one cannot be cast to it. SPG accepted both statements and did nothing.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_cast_is_made_used_listed_and_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TYPE mood AS ENUM ('ok', 'bad')");
    ok(
        &mut s,
        "CREATE FUNCTION mood_int(mood) RETURNS int LANGUAGE sql IMMUTABLE \
         AS $$ SELECT CASE WHEN $1 = 'ok' THEN 1 ELSE 0 END $$",
    );
    // no cast yet: an enum goes to text and to nothing else
    let r = refused(&mut s, "SELECT 'ok'::mood::int");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42846", "cannot cast type mood to integer")
    );
    assert_eq!(one(&mut s, "SELECT 'ok'::mood::text"), "ok");
    ok(
        &mut s,
        "CREATE CAST (mood AS int) WITH FUNCTION mood_int(mood)",
    );
    ok(&mut s, "CREATE CAST (mood AS text) WITH INOUT AS IMPLICIT");
    let r = refused(&mut s, "CREATE CAST (mood AS int4) WITH INOUT");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        (
            "42710",
            "cast from type mood to type integer already exists"
        )
    );
    let r = refused(&mut s, "CREATE CAST (mood AS bigint) WITHOUT FUNCTION");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        (
            "42P17",
            "source and target data types are not physically compatible"
        )
    );
    // PostgreSQL's own casts are there and stay
    let r = refused(&mut s, "CREATE CAST (int AS bigint) WITH INOUT");
    assert_eq!(r.0, "42710");
    let r = refused(&mut s, "DROP CAST IF EXISTS (int AS bigint)");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        (
            "2BP01",
            "cannot drop cast from integer to bigint because it is required by the database system"
        )
    );
    assert_eq!(
        notices(&mut s, "DROP CAST IF EXISTS (int AS text)"),
        [(
            String::from("cast from type pg_catalog.int4 to type text does not exist, skipping"),
            String::new()
        )]
    );
    let r = refused(&mut s, "CREATE CAST (nosuch AS int) WITH INOUT");
    assert_eq!((r.0.as_str(), r.2), ("42704", None));
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, "SELECT 'ok'::mood::int, CAST('bad'::mood AS int)"),
            "1|0"
        );
        assert_eq!(
            ok(
                s,
                "SELECT castsource::regtype, casttarget::regtype, castfunc::regproc, \
                 castcontext, castmethod FROM pg_cast WHERE castsource = 'mood'::regtype \
                 ORDER BY oid"
            ),
            ["mood|integer|mood_int|e|f", "mood|text|-|i|i"]
        );
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    let (e, detail) = err_detail(&mut s, "DROP FUNCTION mood_int(mood)");
    assert_eq!(
        e,
        "2BP01 cannot drop function mood_int(mood) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "cast from mood to integer depends on function mood_int(mood)"
    );
    ok(&mut s, "DROP CAST (mood AS int)");
    let (e, _) = err_detail(&mut s, "DROP CAST (mood AS int)");
    assert_eq!(
        e,
        "42704 cast from type mood to type integer does not exist"
    );
    assert_eq!(
        notices(&mut s, "DROP CAST IF EXISTS (mood AS int)"),
        [(
            String::from("cast from type mood to type pg_catalog.int4 does not exist, skipping"),
            String::new()
        )]
    );
    let r = refused(&mut s, "SELECT 'ok'::mood::int");
    assert_eq!(r.0, "42846");
    let (e, detail) = err_detail(&mut s, "DROP TYPE mood");
    assert_eq!(
        e,
        "2BP01 cannot drop type mood because other objects depend on it"
    );
    assert_eq!(
        detail,
        "function mood_int(mood) depends on type mood\ncast from mood to text depends on type mood"
    );
    ok(&mut s, "DROP TYPE mood CASCADE");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_cast WHERE oid >= 16384"),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A literal read as another type and converted at run time has no
/// position in its input error; one read as the type itself has.
#[test]
fn an_input_error_points_at_a_literal_only_read_as_that_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, position) in [
        ("SELECT 'x'::int", Some("8")),
        ("SELECT 'x'::int4", Some("8")),
        ("SELECT 'x'::pg_catalog.int4", Some("8")),
        ("SELECT 'x'::text::int", None),
        ("SELECT 1 + 'x'::text::int", None),
        ("SELECT 'x'::varchar::int", None),
        ("SELECT 'x'::text::bool", None),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.2.as_deref()), ("22P02", position), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
