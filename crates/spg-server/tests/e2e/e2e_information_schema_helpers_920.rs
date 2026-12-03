//! 9.2.0 — `information_schema`'s helper functions are reached through
//! their schema, as PostgreSQL keeps them.
//!
//! A call written `information_schema._pg_char_max_length(…)` was refused
//! as a function that does not exist, while the bare `_pg_char_max_length`,
//! which no default search path reaches, answered. `_pg_expandarray`
//! returned one NULL instead of a row per element, so the primary-key
//! query PgJDBC's `getPrimaryKeys` sends found no key. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

pub(crate) const GET_PRIMARY_KEYS: &str = "SELECT result.TABLE_CAT, result.TABLE_SCHEM, \
     result.TABLE_NAME, result.COLUMN_NAME, result.KEY_SEQ, result.PK_NAME FROM (SELECT NULL AS \
     TABLE_CAT, n.nspname AS TABLE_SCHEM, ct.relname AS TABLE_NAME, a.attname AS COLUMN_NAME, \
     (information_schema._pg_expandarray(i.indkey)).n AS KEY_SEQ, ci.relname AS PK_NAME, \
     information_schema._pg_expandarray(i.indkey) AS KEYS, a.attnum AS A_ATTNUM FROM \
     pg_catalog.pg_class ct JOIN pg_catalog.pg_attribute a ON (ct.oid = a.attrelid) JOIN \
     pg_catalog.pg_namespace n ON (ct.relnamespace = n.oid) JOIN pg_catalog.pg_index i ON \
     (a.attrelid = i.indrelid) JOIN pg_catalog.pg_class ci ON (ci.oid = i.indexrelid) WHERE true \
     AND ct.relname = E'jt' AND i.indisprimary) result where result.A_ATTNUM = (result.KEYS).x \
     ORDER BY result.table_name, result.pk_name, result.key_seq";

#[test]
fn the_helpers_answer_through_their_schema_and_not_bare() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    ok(
        s,
        "CREATE TABLE jt (a int, b int, c text, PRIMARY KEY (b, a))",
    );
    for (sql, want) in [
        (
            "SELECT information_schema._pg_char_max_length(1043::oid, 14)",
            "10",
        ),
        (
            "SELECT information_schema._pg_char_max_length(25::oid, -1)",
            "NULL",
        ),
        (
            "SELECT information_schema._pg_numeric_precision(23::oid, -1)",
            "32",
        ),
        (
            "SELECT information_schema._pg_char_octet_length(25, -1), \
             information_schema._pg_numeric_precision_radix(1700, -1), \
             information_schema._pg_datetime_precision(1186, -1)",
            "1073741824|10|6",
        ),
        (
            "SELECT information_schema._pg_truetypid(a, t) FROM pg_attribute a JOIN pg_type t \
             ON a.atttypid = t.oid WHERE a.attrelid = 'pg_class'::regclass AND a.attname = 'relname'",
            "19",
        ),
        (
            "SELECT information_schema._pg_expandarray(array[1,2])",
            "(1,1),(2,2)",
        ),
        (
            "SELECT x, n FROM information_schema._pg_expandarray(array[10,20,30])",
            "10|1,20|2,30|3",
        ),
        (
            "SELECT (information_schema._pg_expandarray(i.indkey)).n, \
             (information_schema._pg_expandarray(i.indkey)).x FROM pg_index i \
             WHERE i.indrelid = 'jt'::regclass",
            "1|2,2|1",
        ),
        (
            "SELECT information_schema._pg_interval_type(1186, 470286339), \
             information_schema._pg_interval_type(1186, 262148), \
             information_schema._pg_interval_type(1186, -1)",
            "DAY TO SECOND(3)|YEAR(4)|NULL",
        ),
        (
            "SELECT information_schema._pg_index_position('jt_pkey'::regclass, 1::int2), \
             information_schema._pg_index_position('jt_pkey'::regclass, 2::int2), \
             information_schema._pg_index_position('jt_pkey'::regclass, 3::int2)",
            "2|1|NULL",
        ),
        (
            "SELECT i.indrelid::regclass, k.x, k.n, pg_typeof(k.x) FROM pg_index i CROSS JOIN \
             LATERAL information_schema._pg_expandarray(i.indkey) AS k \
             WHERE i.indrelid = 'jt'::regclass ORDER BY k.n",
            "jt|2|1|smallint,jt|1|2|smallint",
        ),
        (
            "SELECT pg_typeof(information_schema._pg_char_max_length(1043::oid, 14)), \
             pg_typeof(information_schema._pg_interval_type(1186, -1)), \
             pg_typeof(information_schema._pg_expandarray(array[1]))",
            "integer|text|record",
        ),
        (
            "SELECT (information_schema._pg_expandarray(NULL::int[])).n",
            "",
        ),
        (
            GET_PRIMARY_KEYS,
            "NULL|public|jt|b|1|jt_pkey,NULL|public|jt|a|2|jt_pkey",
        ),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
    ok(
        s,
        "PREPARE p AS SELECT information_schema._pg_char_max_length($1, $2)",
    );
    assert_eq!(one(s, "EXECUTE p(1043, 24)"), "20");
    for (call, types) in [
        ("_pg_char_max_length(1043::oid, 14)", "oid, integer"),
        ("_pg_numeric_precision(23::oid, -1)", "oid, integer"),
        ("_pg_index_position(1::oid, 1::int2)", "oid, smallint"),
        ("_pg_expandarray(array[1,2])", "integer[]"),
        ("pg_catalog._pg_expandarray(array[1,2])", "integer[]"),
        ("public._pg_expandarray(array[1,2])", "integer[]"),
        ("information_schema._pg_expandarray(3)", "integer"),
        ("information_schema._pg_char_max_length(1043)", "integer"),
        (
            "information_schema._pg_char_max_length(1043, 14::bigint)",
            "integer, bigint",
        ),
        (
            "information_schema._pg_index_position('jt_pkey'::regclass, 1)",
            "regclass, integer",
        ),
        ("information_schema._pg_truetypid(1, 2)", "integer, integer"),
    ] {
        let name = call.split('(').next().unwrap();
        assert_eq!(
            err(s, &format!("SELECT {call}")),
            format!("42883 function {name}({types}) does not exist"),
            "{call}"
        );
    }
    assert_eq!(
        err(s, "SELECT * FROM _pg_expandarray(array[1,2])"),
        "42883 function _pg_expandarray(integer[]) does not exist"
    );
    assert_eq!(
        err(s, "SELECT * FROM information_schema._pg_expandarray(3)"),
        "42883 function information_schema._pg_expandarray(integer) does not exist"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_bare_helper_is_found_where_the_search_path_lists_the_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    ok(s, "SET search_path = public, information_schema");
    for (sql, want) in [
        ("SELECT _pg_char_max_length(1043::oid, 14)", "10"),
        ("SELECT pg_typeof(_pg_char_max_length(1043, 14))", "integer"),
        ("SELECT _pg_expandarray(array[1,2])", "(1,1),(2,2)"),
        ("SELECT (_pg_expandarray(array[7,8])).x", "7,8"),
        ("SELECT * FROM _pg_expandarray(array[7,8])", "7|1,8|2"),
        (
            "SELECT (SELECT sum(x) FROM _pg_expandarray(array[7,8]))",
            "15",
        ),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
    assert_eq!(
        err(s, "SELECT _pg_char_max_length(1043)"),
        "42883 function _pg_char_max_length(integer) does not exist"
    );
    ok(
        s,
        "CREATE VIEW v AS SELECT _pg_char_max_length(1043, 14) AS l, x, n \
         FROM _pg_expandarray(array[7,8])",
    );
    ok(
        s,
        "CREATE FUNCTION w(int) RETURNS int LANGUAGE sql AS 'SELECT _pg_char_max_length(1043, $1)'",
    );
    assert_eq!(one(s, "SELECT w(14)"), "10");
    ok(s, "SET search_path = public");
    assert_eq!(one(s, "SELECT * FROM v"), "10|7|1,10|8|2");
    assert_eq!(
        err(s, "SELECT _pg_char_max_length(1043::oid, 14)"),
        "42883 function _pg_char_max_length(oid, integer) does not exist"
    );
    ok(
        s,
        "CREATE FUNCTION _pg_char_max_length(oid, int) RETURNS int LANGUAGE sql AS 'SELECT 77'",
    );
    assert_eq!(
        one(
            s,
            "SELECT _pg_char_max_length(1043::oid, 14), \
             information_schema._pg_char_max_length(1043::oid, 14)"
        ),
        "77|10"
    );
    // nor does a view's call take that function's parameter types
    for sql in [
        "CREATE FUNCTION _pg_interval_type(bigint, bigint) RETURNS int LANGUAGE sql AS 'SELECT 7'",
        "CREATE VIEW vi AS SELECT information_schema._pg_interval_type(1186, 262148) AS i",
    ] {
        ok(s, sql);
    }
    assert_eq!(one(s, "SELECT * FROM vi"), "YEAR(4)");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_function_in_from_may_be_written_with_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE FUNCTION sa.f(int) RETURNS SETOF int LANGUAGE sql AS 'SELECT generate_series(1, $1)'",
        "CREATE FUNCTION sa.g(a int) RETURNS TABLE(x int, y text) LANGUAGE sql \
         AS $$SELECT a, 'q' UNION ALL SELECT a + 1, 'r'$$",
        "CREATE VIEW v AS SELECT * FROM sa.f(2)",
    ] {
        ok(s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM sa.f(2)", "1,2"),
        ("SELECT f FROM sa.f(2)", "1,2"),
        ("SELECT * FROM sa.g(2) AS z", "2|q,3|r"),
        (
            "SELECT z.x, z.y FROM generate_series(1, 2) i, LATERAL sa.g(i) z",
            "1|q,2|r,2|q,3|r",
        ),
        ("SELECT * FROM v", "1,2"),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
    assert_eq!(
        err(s, "SELECT * FROM sa.nosuch(2)"),
        "42883 function sa.nosuch(integer) does not exist"
    );
    assert_eq!(
        err(s, "SELECT * FROM nosuch.f(2)"),
        "3F000 schema \"nosuch\" does not exist"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
