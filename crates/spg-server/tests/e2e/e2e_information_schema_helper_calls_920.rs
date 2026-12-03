//! 9.2.0 — which function a bare call of an `information_schema` helper
//! reaches, in every place one may stand, and how its arguments are read.
//!
//! A user function of the same name was taken wherever the search path put
//! it, and whether or not it took the arguments; a bare helper in the FROM
//! of anything but a SELECT or an `INSERT … SELECT` was not found; and a
//! parameter's declared type was not looked at. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{msg, ok, unique_dir};
use std::io::Write;
use std::net::TcpStream;

const PATHS: [&str; 2] = ["information_schema, public", "public, information_schema"];

#[test]
fn the_search_path_and_the_arguments_choose_between_a_helper_and_a_user_function() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    let call = "SELECT _pg_char_max_length(1043::oid, 14)";
    let in_from = "SELECT * FROM _pg_char_max_length(1043::oid, 14)";
    ok(
        s,
        "CREATE FUNCTION _pg_char_max_length(oid, int) RETURNS int LANGUAGE sql AS 'SELECT 77'",
    );
    for (path, want) in PATHS.iter().zip(["10", "77"]) {
        ok(s, &format!("SET search_path = {path}"));
        assert_eq!(one(s, call), want, "{path}");
        assert_eq!(one(s, in_from), want, "{path}");
    }
    ok(s, "SET search_path = information_schema");
    assert_eq!(one(s, call), "10");
    ok(s, "SET search_path = public");
    ok(s, "DROP FUNCTION _pg_char_max_length(oid, int)");
    ok(
        s,
        "CREATE FUNCTION _pg_char_max_length(text) RETURNS int LANGUAGE sql AS 'SELECT 78'",
    );
    for path in PATHS {
        ok(s, &format!("SET search_path = {path}"));
        assert_eq!(one(s, call), "10", "{path}");
        assert_eq!(one(s, in_from), "10", "{path}");
        assert_eq!(one(s, "SELECT _pg_char_max_length('a'::text)"), "78");
    }
    ok(s, "SET search_path = public");
    assert_eq!(
        err(s, call),
        "42883 function _pg_char_max_length(oid, integer) does not exist"
    );
    for sql in [
        "CREATE FUNCTION _pg_char_max_length(int, int) RETURNS int LANGUAGE sql AS 'SELECT 79'",
        "CREATE FUNCTION _pg_expandarray(int[]) RETURNS SETOF int LANGUAGE sql AS 'SELECT 80'",
        "CREATE FUNCTION _pg_expandarray(text) RETURNS SETOF int LANGUAGE sql AS 'SELECT 81'",
    ] {
        ok(s, sql);
    }
    for path in PATHS {
        ok(s, &format!("SET search_path = {path}"));
        for (sql, want) in [
            (call, "10"),
            ("SELECT _pg_char_max_length(1043, 14)", "79"),
            ("SELECT _pg_expandarray(array[5])", "80"),
            ("SELECT * FROM _pg_expandarray(array[5])", "80"),
            ("SELECT * FROM _pg_expandarray('x'::text)", "81"),
            ("SELECT _pg_expandarray(array['q'])", "(q,1)"),
        ] {
            assert_eq!(one(s, sql), want, "{path}: {sql}");
        }
    }
    ok(
        s,
        "CREATE VIEW vx AS SELECT _pg_char_max_length(1043::oid, 14) a, \
         _pg_char_max_length(1043, 14) b",
    );
    ok(s, "SET search_path = public");
    assert_eq!(one(s, "SELECT * FROM vx"), "10|79");
}

#[test]
fn a_bare_helper_is_found_in_every_statement_that_reads_from() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    ok(s, "SET search_path = public, information_schema");
    ok(s, "CREATE TABLE u (a int, c int)");
    ok(s, "INSERT INTO u VALUES (1, NULL), (2, NULL)");
    for (made, read, want) in [
        (
            "CREATE TABLE ct AS SELECT * FROM _pg_expandarray(array[7, 8])",
            "SELECT * FROM ct",
            "7|1,8|2",
        ),
        (
            "CREATE MATERIALIZED VIEW mv AS SELECT * FROM _pg_expandarray(array[7])",
            "SELECT * FROM mv",
            "7|1",
        ),
        (
            "UPDATE u SET c = e.n FROM _pg_expandarray(array[2, 1]) e WHERE e.x = u.a",
            "SELECT * FROM u ORDER BY a",
            "1|2,2|1",
        ),
        (
            "DELETE FROM u USING _pg_expandarray(array[2]) e WHERE e.x = u.a",
            "SELECT * FROM u",
            "1|2",
        ),
        (
            "CREATE FUNCTION f1() RETURNS SETOF int LANGUAGE sql \
             AS 'SELECT n FROM _pg_expandarray(array[5, 6])'",
            "SELECT * FROM f1()",
            "1,2",
        ),
        (
            "CREATE FUNCTION f2() RETURNS SETOF int LANGUAGE plpgsql \
             AS 'BEGIN RETURN QUERY SELECT n FROM _pg_expandarray(array[5, 6]); END'",
            "SELECT * FROM f2()",
            "1,2",
        ),
        (
            "CREATE FUNCTION f3() RETURNS int LANGUAGE plpgsql AS 'DECLARE r int; \
             BEGIN SELECT max(n) INTO r FROM _pg_expandarray(array[5, 6]); RETURN r; END'",
            "SELECT f3()",
            "2",
        ),
        (
            "BEGIN",
            "DECLARE c CURSOR FOR SELECT * FROM _pg_expandarray(array[3, 4])",
            "",
        ),
    ] {
        ok(s, made);
        assert_eq!(one(s, read), want, "{made}");
    }
    assert_eq!(one(s, "FETCH ALL FROM c"), "3|1,4|2");
    ok(s, "COMMIT");
    assert_eq!(
        one(
            s,
            "EXPLAIN (COSTS OFF) SELECT * FROM _pg_expandarray(array[1])"
        ),
        "Function Scan on _pg_expandarray"
    );
    // kept as it was made, whatever the path is later
    ok(s, "SET search_path = public");
    ok(s, "REFRESH MATERIALIZED VIEW mv");
    assert_eq!(one(s, "SELECT * FROM mv"), "7|1");
}

#[test]
fn a_correlated_array_keeps_its_element_type() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    ok(s, "CREATE TABLE bt (b bigint[], i smallint[], d int[])");
    ok(s, "INSERT INTO bt VALUES ('{10,20}', '{1}', '{3,NULL}')");
    let from = |c: &str| format!("FROM bt, information_schema._pg_expandarray(bt.{c}) e");
    for (items, col, want) in [
        ("x, n, pg_typeof(x)", "b", "10|1|bigint,20|2|bigint"),
        ("x, pg_typeof(x)", "i", "1|smallint"),
        ("x, pg_typeof(x)", "d", "3|integer,NULL|integer"),
        ("x * 300000000", "b", "3000000000,6000000000"),
    ] {
        let sql = format!("SELECT {items} {}", from(col));
        assert_eq!(one(s, &sql), want, "{sql}");
    }
    ok(s, &format!("CREATE TABLE c AS SELECT x {}", from("b")));
    assert_eq!(one(s, "SELECT pg_typeof(x) FROM c LIMIT 1"), "bigint");
}

#[test]
fn a_parameter_has_the_type_declared_for_it() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for (types, call, refused) in [
        ("(int)", "SELECT nosuch($1)", "nosuch(integer)"),
        ("(int)", "SELECT nosuch($2, $1)", "nosuch(unknown, integer)"),
        ("", "SELECT nosuch($1)", "nosuch(unknown)"),
        ("(unknown)", "SELECT nosuch($1)", "nosuch(unknown)"),
        ("(int)", "SELECT * FROM nosuch($1)", "nosuch(integer)"),
        ("(int[])", "SELECT nosuch($1)", "nosuch(integer[])"),
        (
            "(varchar)",
            "SELECT nosuch($1)",
            "nosuch(character varying)",
        ),
        (
            "(text)",
            "SELECT information_schema._pg_char_max_length($1, 3)",
            "information_schema._pg_char_max_length(text, integer)",
        ),
    ] {
        assert_eq!(
            err(s, &format!("PREPARE p{types} AS {call}")),
            format!("42883 function {refused} does not exist"),
            "{types} {call}"
        );
    }
    ok(
        s,
        "PREPARE p(int[]) AS SELECT * FROM information_schema._pg_expandarray($1)",
    );
    assert_eq!(one(s, "EXECUTE p('{4,5}')"), "4|1,5|2");
}

#[test]
fn an_untyped_argument_is_read_as_its_parameter_is_declared() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for sql in [
        "PREPARE q AS SELECT * FROM information_schema._pg_expandarray($1)",
        "SELECT information_schema._pg_expandarray(NULL)",
        "SELECT information_schema._pg_expandarray('{1,2}')",
        "SELECT * FROM information_schema._pg_expandarray(NULL)",
        "SELECT * FROM information_schema._pg_expandarray('{1,2}')",
    ] {
        assert_eq!(
            err(s, sql),
            "42804 could not determine polymorphic type because input has type unknown",
            "{sql}"
        );
    }
    for (call, want) in [
        (
            "_pg_char_max_length('abc', 3)",
            "22P02 invalid input syntax for type oid: \"abc\"",
        ),
        (
            "_pg_char_max_length(1043, 'x')",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
        (
            "_pg_index_position(1, 'x')",
            "22P02 invalid input syntax for type smallint: \"x\"",
        ),
        (
            "_pg_char_max_length('99999999999', 3)",
            "22003 value \"99999999999\" is out of range for type oid",
        ),
        (
            "_pg_truetypid('x', NULL)",
            "22P02 malformed record literal: \"x\"",
        ),
    ] {
        for from in ["SELECT", "SELECT * FROM"] {
            let sql = format!("{from} information_schema.{call}");
            assert_eq!(err(s, &sql), want, "{sql}");
        }
    }
    assert_eq!(
        one(
            s,
            "SELECT information_schema._pg_char_max_length('1043', '14')"
        ),
        "10"
    );
}

#[test]
fn a_quoted_pg_catalog_is_stepped_over_in_from() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for (sql, want) in [
        (
            "SELECT * FROM \"pg_catalog\".\"generate_series\"(1, 2)",
            "1,2",
        ),
        ("SELECT * FROM \"pg_catalog\".unnest(array[1, 2])", "1,2"),
        (
            "SELECT * FROM \"pg_catalog\".jsonb_each('{\"a\":1}')",
            "a|1",
        ),
        (
            "SELECT * FROM (VALUES (2)) v(n), LATERAL \"pg_catalog\".generate_series(1, v.n) x",
            "2|1,2|2",
        ),
        (
            "SELECT * FROM ROWS FROM (pg_catalog.generate_series(1, 2), \
             \"pg_catalog\".\"generate_series\"(5, 5)) z",
            "1|5,2|NULL",
        ),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
}

fn send(out: &mut Vec<u8>, kind: u8, body: &[u8]) {
    out.push(kind);
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Parse with declared `oids`, Bind with no arguments, Describe, Execute:
/// the result's type oids and the rows, or the error as `CODE message`.
fn extended(s: &mut TcpStream, sql: &str, oids: &[u32]) -> Result<(Vec<u32>, Vec<String>), String> {
    let mut parse = [b"\0", sql.as_bytes(), b"\0"].concat();
    parse.extend_from_slice(&(oids.len() as u16).to_be_bytes());
    for o in oids {
        parse.extend_from_slice(&o.to_be_bytes());
    }
    let mut out = Vec::new();
    send(&mut out, b'P', &parse);
    send(&mut out, b'B', &[0; 8]);
    send(&mut out, b'D', b"P\0");
    send(&mut out, b'E', &[0; 5]);
    send(&mut out, b'S', b"");
    s.write_all(&out).unwrap();
    let (mut types, mut rows, mut refused) = (Vec::new(), Vec::new(), None);
    let int = |b: &[u8]| u32::from_be_bytes(b[..4].try_into().unwrap());
    loop {
        let (kind, body) = msg(s);
        match kind {
            b'T' => {
                let mut rest = &body[2..];
                while !rest.is_empty() {
                    let end = rest.iter().position(|b| *b == 0).unwrap() + 1;
                    types.push(int(&rest[end + 6..]));
                    rest = &rest[end + 18..];
                }
            }
            b'D' => {
                let (mut rest, mut cells) = (&body[2..], Vec::new());
                while !rest.is_empty() {
                    let len = int(rest);
                    rest = &rest[4..];
                    if len == u32::MAX {
                        cells.push("NULL".to_string());
                        continue;
                    }
                    let (cell, after) = rest.split_at(len as usize);
                    cells.push(String::from_utf8_lossy(cell).into_owned());
                    rest = after;
                }
                rows.push(cells.join("|"));
            }
            b'E' => {
                let field = |k: u8| {
                    let f = body.split(|b| *b == 0).find(|f| f.first() == Some(&k));
                    String::from_utf8_lossy(&f.unwrap()[1..]).into_owned()
                };
                refused = Some(format!("{} {}", field(b'C'), field(b'M')));
            }
            b'Z' => return refused.map_or(Ok((types, rows)), Err),
            _ => {}
        }
    }
}

/// As a driver sends them: PgJDBC's primary-key query, and a Parse that
/// declares the type of a function's argument.
#[test]
fn the_extended_protocol_reaches_the_helpers_too() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    ok(s, "CREATE TABLE jt (a int, b int, PRIMARY KEY (b, a))");
    let keys = crate::e2e_information_schema_helpers_920::GET_PRIMARY_KEYS;
    let (types, rows) = extended(s, keys, &[]).unwrap();
    assert_eq!(types, [25, 19, 19, 19, 23, 19]);
    assert_eq!(
        rows,
        ["NULL|public|jt|b|1|jt_pkey", "NULL|public|jt|a|2|jt_pkey"]
    );
    for (oid, named) in [(23, "integer"), (1007, "integer[]"), (0, "unknown")] {
        assert_eq!(
            extended(s, "SELECT nosuch($1)", &[oid]),
            Err(format!("42883 function nosuch({named}) does not exist"))
        );
    }
}
