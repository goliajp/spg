//! 9.2.0 — the columns a statement over a user function describes as
//! (the extended protocol's RowDescription, psql's `\gdesc`). A FROM item
//! of a function returning a table's row type, a composite type or a
//! scalar was one text column named for the function; a call in the
//! select list returning a row type, a TABLE, or a cast to a table's row
//! type was text. Also `CREATE TABLE AS` and `SELECT INTO` over a function
//! whose body reads a table unqualified: 9.2 ran them on the empty search
//! path PostgreSQL gives only a materialized view's functions, so they
//! failed with `relation … does not exist`. Expected shapes are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

/// Each described column as `name type`, a row type by its key and a
/// record as `record`.
fn shape(e: &Engine, sql: &str) -> String {
    let stmt = spg_sql::parser::parse_statement(sql).unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let (_, cols) = e.describe_prepared(&stmt);
    let one = |c: &spg_storage::ColumnSchema| {
        let ty = match (&c.user_composite_type, &c.record_fields) {
            (Some(k), _) => k.clone(),
            (None, Some(_)) => String::from("record"),
            _ => format!("{:?}", c.ty),
        };
        format!("{} {ty}", c.name)
    };
    cols.iter().map(one).collect::<Vec<_>>().join(", ")
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE gd (x int, y text)",
        "INSERT INTO gd VALUES (1, 'p')",
        "CREATE TYPE gdc AS (a int, b numeric)",
        "CREATE FUNCTION gs() RETURNS SETOF gd LANGUAGE sql AS 'SELECT * FROM gd'",
        "CREATE FUNCTION gr() RETURNS gd LANGUAGE sql AS 'SELECT * FROM gd'",
        "CREATE FUNCTION gc() RETURNS gdc LANGUAGE sql AS 'SELECT 1, 2.5'",
        "CREATE FUNCTION gt() RETURNS TABLE (k int, v text) LANGUAGE sql AS 'SELECT 1, ''a'''",
        "CREATE FUNCTION gi() RETURNS int LANGUAGE sql AS 'SELECT x FROM gd'",
        "CREATE FUNCTION gp() RETURNS SETOF gd LANGUAGE plpgsql AS \
         'BEGIN RETURN QUERY SELECT * FROM gd; END'",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn a_user_function_describes_as_it_is_declared() {
    let e = engine();
    for (sql, want) in [
        ("SELECT * FROM gs()", "x Int, y Text"),
        ("SELECT * FROM gr()", "x Int, y Text"),
        (
            "SELECT * FROM gc()",
            "a Int, b Numeric { precision: 0, scale: 0 }",
        ),
        ("SELECT * FROM gp()", "x Int, y Text"),
        ("SELECT * FROM gi()", "gi Int"),
        ("SELECT y FROM gs()", "y Text"),
        (
            "SELECT gs(), gr(), gc(), gt()",
            "gs gd, gr gd, gc gdc, gt record",
        ),
        (
            "SELECT (gr()).y, (gc()).b",
            "y Text, b Numeric { precision: 0, scale: 0 }",
        ),
        ("SELECT row(1, 'p')::gd", "row gd"),
    ] {
        assert_eq!(shape(&e, sql), want, "{sql}");
    }
}

#[test]
fn create_table_as_reads_a_function_body_on_the_sessions_path() {
    let mut e = engine();
    for (sql, want) in [
        (
            "SELECT pg_typeof(gr()), pg_typeof(gc()), pg_typeof(gt())",
            "gd|gdc|record",
        ),
        ("CREATE TABLE t1 AS SELECT gi() v", ""),
        ("SELECT * FROM t1", "1"),
        ("SELECT gi() v INTO t2", ""),
        ("SELECT * FROM t2", "1"),
        ("CREATE TABLE t3 AS SELECT (gr()).y", ""),
        ("SELECT * FROM t3", "p"),
        ("CREATE TABLE t4 AS SELECT gr() r", ""),
        (
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 't4'::regclass AND attnum > 0",
            "gd",
        ),
        ("SELECT (r).x + 1 FROM t4", "2"),
        (
            "CREATE MATERIALIZED VIEW m1 AS SELECT gi() v",
            "ERROR:  42P01: relation \"gd\" does not exist\nQUERY:  15\u{1f}SELECT x FROM gd\n\
             CONTEXT:  SQL function \"gi\" during inlining",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn create_table_as_keeps_a_whole_rows_type() {
    let mut e = Engine::new();
    let types = "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attrelid::regclass::text) \
                 FROM pg_attribute WHERE attrelid IN ('c1'::regclass, 'c2'::regclass) AND attnum > 0";
    for (sql, want) in [
        ("CREATE TABLE gd (x int, y text)", ""),
        ("INSERT INTO gd VALUES (1, 'p')", ""),
        ("CREATE TABLE c1 AS SELECT t FROM gd t", ""),
        ("CREATE TEMP TABLE gd (z text)", ""),
        (
            "CREATE FUNCTION gr() RETURNS public.gd LANGUAGE sql AS 'SELECT * FROM public.gd'",
            "",
        ),
        ("CREATE TABLE c2 AS SELECT gr() r, t FROM public.gd t", ""),
        (types, "public.gd,public.gd,public.gd"),
        ("SELECT (t).x FROM c1", "1"),
        ("SELECT (r).y, (t).x FROM c2", "p|1"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
