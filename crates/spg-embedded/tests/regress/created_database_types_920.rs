//! 9.2.0 — a user type's name is written as in the datadir's own database:
//! bare where the search path reaches it (`'ok'::mood` in a view,
//! `'p'::t` in a column default), with its schema where another type of
//! the name comes first (`'p'::public.t` behind `early.t`), and a default
//! cast to the column's own type is accepted. In a database made by
//! CREATE DATABASE every one was written `public.…`, and `DEFAULT
//! 'x'::en` was refused as "of type public.en"; in the datadir's own the
//! default behind `early.t` was written bare. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn one(db: &mut Database, sql: &str) -> String {
    match &db.query(sql).unwrap()[0][0] {
        Value::Text(s) => s.to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

#[test]
fn a_user_type_is_written_as_the_path_reaches_it() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("RESET search_path").unwrap();
        for sql in [
            "CREATE TYPE mood AS ENUM ('ok')",
            "CREATE TABLE tt (a int)",
            "CREATE VIEW v AS SELECT 'ok'::mood AS m, '{ok}'::mood[] AS a FROM tt",
            "CREATE TYPE en AS ENUM ('x')",
            "CREATE TABLE a4 (e en DEFAULT 'x'::en)",
            "CREATE TYPE t AS ENUM ('p', 'q')",
            "CREATE TABLE d3 (c t DEFAULT 'p')",
            "CREATE SCHEMA early",
            "CREATE TYPE early.t AS ENUM ('x')",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            one(&mut db, "SELECT pg_get_viewdef('v')"),
            " SELECT 'ok'::mood AS m,\n    '{ok}'::mood[] AS a\n   FROM tt;",
            "{database}"
        );
        let default = "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.d3'::regclass";
        db.execute("SET search_path = early, public").unwrap();
        assert_eq!(one(&mut db, default), "'p'::public.t", "{database}");
        db.execute("RESET search_path").unwrap();
        assert_eq!(one(&mut db, default), "'p'::t", "{database}");
    }
}

#[test]
fn a_user_type_is_named_and_assigned_alike_in_both_databases() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("RESET search_path").unwrap();
        for sql in [
            "CREATE TYPE mood AS ENUM ('ok', 'no')",
            "CREATE DOMAIN dm AS int",
            "CREATE TABLE ck (c mood CONSTRAINT ck_c CHECK (c <> 'no'))",
            "CREATE TABLE tt (m mood, d dm)",
            "CREATE VIEW vw AS SELECT m FROM tt WHERE m = 'ok'",
            "INSERT INTO tt VALUES ('ok', 1)",
            "CREATE TABLE t2 (m mood, d dm)",
            "INSERT INTO t2 SELECT m, d FROM tt",
            "INSERT INTO t2 (m, d) SELECT tt.m, tt.d FROM tt",
            "UPDATE t2 SET m = tt.m, d = tt.d FROM tt",
            "UPDATE t2 SET m = (SELECT m FROM tt LIMIT 1)",
            "INSERT INTO t2 VALUES ((SELECT m FROM tt LIMIT 1), 2)",
            "CREATE FUNCTION sf(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a + b'",
            "CREATE AGGREGATE ag(int) (sfunc = sf, stype = int)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        let check = "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'ck_c'";
        assert_eq!(
            one(&mut db, check),
            "CHECK ((c <> 'no'::mood))",
            "{database}"
        );
        assert_eq!(
            one(&mut db, "SELECT pg_get_viewdef('vw')"),
            " SELECT m\n   FROM tt\n  WHERE (m = 'ok'::mood);",
            "{database}"
        );
        assert_eq!(one(&mut db, "SELECT count(*) FROM t2"), "3", "{database}");
        let transfn = "SELECT aggtransfn FROM pg_aggregate WHERE aggfnoid = 'public.ag'::regproc";
        assert_eq!(one(&mut db, transfn), "sf", "{database}");
        db.execute("SET search_path = pg_catalog").unwrap();
        assert_eq!(one(&mut db, transfn), "public.sf", "{database}");
        assert_eq!(
            one(&mut db, check),
            "CHECK ((c <> 'no'::public.mood))",
            "{database}"
        );
    }
}

#[test]
fn a_call_with_no_function_names_its_composite_argument_as_written() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE TYPE pair AS (a int, b text)",
            "CREATE SCHEMA sa",
            "CREATE TYPE sa.p2 AS (a int)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            (
                "SELECT hstore(ROW(1, 'x')::pair)",
                "function hstore(pair) does not exist",
            ),
            (
                "SELECT populate_record(NULL::pair, NULL)",
                "function populate_record(pair, unknown) does not exist",
            ),
            (
                "SELECT hstore(ROW(1)::sa.p2)",
                "function hstore(sa.p2) does not exist",
            ),
        ] {
            let err = db.query(sql).unwrap_err().to_string();
            assert!(err.contains(want), "{database}: {sql}: {err}");
        }
    }
}

#[test]
fn an_array_of_an_enum_from_a_subquery_keeps_its_type() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'sad')",
        "CREATE TABLE tt (m mood)",
        "INSERT INTO tt VALUES ('sad')",
    ] {
        db.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT pg_typeof((SELECT ARRAY[m] FROM tt LIMIT 1))::text",
            "mood[]",
        ),
        ("SELECT pg_typeof((SELECT m FROM tt LIMIT 1))::text", "mood"),
        ("SELECT (SELECT ARRAY[m] FROM tt LIMIT 1)::text", "{sad}"),
    ] {
        assert_eq!(one(&mut db, sql), want, "{sql}");
    }
}

/// A column of a user type is that type in a created database too: a
/// column added with a default cast to its type takes it, an operator, a
/// CASE arm's literal and a cast name the type bare, and a user cast from
/// it is found. In a database made by CREATE DATABASE the added column's
/// default was refused as "of type en" against a column "of type en".
#[test]
fn a_column_of_a_user_type_is_that_type_in_both_databases() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("RESET search_path").unwrap();
        for sql in [
            "CREATE TYPE en AS ENUM ('x')",
            "CREATE TABLE ot (c en)",
            "INSERT INTO ot VALUES ('x')",
            "ALTER TABLE ot ADD COLUMN d en DEFAULT 'x'::en",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            (
                "SELECT c + 1 FROM ot",
                "operator does not exist: en + integer",
            ),
            (
                "SELECT CASE WHEN true THEN c ELSE 'zz' END FROM ot",
                "invalid input value for enum en: \"zz\"",
            ),
            ("SELECT c::int FROM ot", "cannot cast type en to integer"),
        ] {
            let err = db.query(sql).unwrap_err().to_string();
            assert!(err.contains(want), "{database}: {sql}: {err}");
        }
        for sql in [
            "CREATE FUNCTION en_int(en) RETURNS int LANGUAGE sql AS 'SELECT 7'",
            "CREATE CAST (en AS int) WITH FUNCTION en_int(en)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(one(&mut db, "SELECT c::int FROM ot"), "7", "{database}");
    }
}
