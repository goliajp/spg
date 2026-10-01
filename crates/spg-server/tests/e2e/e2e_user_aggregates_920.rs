//! 9.2.0 — `CREATE AGGREGATE` makes an aggregate.
//!
//! It reported success and made nothing, so a call said the function does
//! not exist, `pg_aggregate` did not exist at all, and `DROP` / `ALTER
//! AGGREGATE` knew only the built-in aggregates. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::{notices, start_locale};
use crate::e2e_drop_column_920::{across_restarts, err, one};
use crate::e2e_error_position_900::{
    PgMessage, field, open, query, read_until_ready, refused, send_msg,
};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 23] = [
    "CREATE SCHEMA s1",
    "CREATE FUNCTION add2(int, int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 + $2'",
    "CREATE FUNCTION add2s(int, int) RETURNS int LANGUAGE sql IMMUTABLE STRICT \
     AS 'SELECT $1 + $2'",
    "CREATE FUNCTION fin(int) RETURNS text LANGUAGE sql AS $$SELECT 'v=' || $1$$",
    "CREATE FUNCTION cnt(bigint) RETURNS bigint LANGUAGE sql AS 'SELECT $1 + 1'",
    "CREATE FUNCTION wsum(numeric, numeric, numeric) RETURNS numeric LANGUAGE sql \
     AS 'SELECT $1 + $2 * $3'",
    "CREATE FUNCTION catp(text, text) RETURNS text LANGUAGE plpgsql AS $$BEGIN \
     IF $1 IS NULL THEN RETURN $2; END IF; RETURN $1 || ',' || $2; END$$",
    "CREATE FUNCTION finx(text, text) RETURNS text LANGUAGE sql \
     AS $$SELECT coalesce($1, 'none') || '!'$$",
    "CREATE AGGREGATE mysum(int) (SFUNC = add2, STYPE = int, INITCOND = '0')",
    "CREATE AGGREGATE mysum2(int) (SFUNC = add2, STYPE = int)",
    "CREATE AGGREGATE myfin(int) (SFUNC = add2, STYPE = int, INITCOND = '0', FINALFUNC = fin)",
    "CREATE AGGREGATE s1.agg3(int) (SFUNC = add2, STYPE = int)",
    "CREATE AGGREGATE oldstyle (BASETYPE = int, SFUNC = add2, STYPE = int, INITCOND = '10')",
    "CREATE AGGREGATE ssum(int) (SFUNC = add2s, STYPE = int)",
    "CREATE AGGREGATE mycount(*) (SFUNC = cnt, STYPE = bigint, INITCOND = '0')",
    "CREATE AGGREGATE wavg(numeric, numeric) (SFUNC = wsum, STYPE = numeric, INITCOND = '0')",
    "CREATE AGGREGATE cat(text) (SFUNC = catp, STYPE = text)",
    "CREATE AGGREGATE catx(text) (SFUNC = catp, STYPE = text, FINALFUNC = finx, \
     FINALFUNC_EXTRA)",
    "COMMENT ON AGGREGATE mysum(int) IS 'sum it'",
    "CREATE TABLE t (g int, x int, s text)",
    "INSERT INTO t VALUES (1, 1, 'a'), (1, 2, 'b'), (2, 5, NULL), (2, NULL, 'c'), (3, NULL, NULL)",
    "CREATE TABLE u (x int, s text)",
    "INSERT INTO u VALUES (1, 'b'), (2, 'a'), (2, 'c'), (NULL, 'a')",
];

#[test]
fn an_aggregate_is_made_used_and_kept() {
    let dir = unique_dir();
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        let rows = |s: &mut _, sql| crate::e2e_table_locks_920::ok(s, sql).join(",");
        assert_eq!(
            rows(
                s,
                "SELECT g, mysum(x), mysum2(x), myfin(x), s1.agg3(x), oldstyle(x) \
                 FROM t GROUP BY g ORDER BY g"
            ),
            "1|3|NULL|v=3|NULL|13,2|NULL|NULL|NULL|NULL|NULL,3|NULL|NULL|NULL|NULL|NULL"
        );
        assert_eq!(
            rows(
                s,
                "SELECT g, ssum(x), mycount(*), wavg(x, 2), cat(s), catx(s) \
                 FROM t GROUP BY g ORDER BY g"
            ),
            "1|3|2|6|a,b|a,b!,2|5|2|NULL|c|c!,3|NULL|1|NULL|NULL|none!"
        );
        assert_eq!(
            rows(
                s,
                "SELECT mysum(x) OVER (ORDER BY g, x) FROM t ORDER BY g, x"
            ),
            "1,3,8,NULL,NULL"
        );
        assert_eq!(
            rows(
                s,
                "SELECT s, ssum(x) OVER (ORDER BY s, x ROWS BETWEEN 1 PRECEDING AND \
                 CURRENT ROW) FROM u ORDER BY s, x"
            ),
            "a|2,a|2,b|1,c|3"
        );
        for (sql, want) in [
            ("SELECT mysum(x), mysum2(x) FROM t WHERE false", "0|NULL"),
            (
                "SELECT ssum(x), mycount(*), cat(s ORDER BY s DESC), catx(s) FROM t WHERE false",
                "NULL|0|NULL|none!",
            ),
            ("SELECT mysum(x) FILTER (WHERE g = 1) FROM t", "3"),
            (
                "SELECT ssum(DISTINCT x), ssum(x), cat(DISTINCT s), cat(s ORDER BY s DESC), \
                 cat(DISTINCT s ORDER BY s DESC) FROM u",
                "3|5|a,b,c|c,b,a,a|c,b,a",
            ),
            (
                "SELECT wavg(x, 2), wavg(x, 3) FROM u WHERE x IS NOT NULL",
                "10|15",
            ),
            (
                "SELECT string_agg(aggfnoid::regprocedure || ':' || aggkind::text || ':' || \
                 aggtransfn || ':' || aggfinalfn || ':' || aggtranstype::regtype || ':' || \
                 coalesce(agginitval, '-') || ':' || aggfinalextra, ' ' ORDER BY aggfnoid) \
                 FROM pg_aggregate WHERE aggfnoid::oid >= 16384 AND aggfnoid::text IN \
                 ('mysum', 'myfin', 'catx', 'mycount', 'oldstyle')",
                "mysum(integer):n:add2:-:integer:0:false \
                 myfin(integer):n:add2:fin:integer:0:false \
                 oldstyle(integer):n:add2:-:integer:10:false \
                 mycount():n:cnt:-:bigint:0:false \
                 catx(text):n:catp:finx:text:-:true",
            ),
            (
                "SELECT string_agg(proname || ':' || prokind::text || ':' || pronargs || ':' || \
                 prosrc || ':' || prorettype::regtype, ' ' ORDER BY proname) FROM pg_proc \
                 WHERE prokind = 'a' AND oid >= 16384 AND proname IN ('mycount', 'wavg', 'catx')",
                "catx:a:1:aggregate_dummy:text mycount:a:0:aggregate_dummy:bigint \
                 wavg:a:2:aggregate_dummy:numeric",
            ),
            (
                "SELECT 'mysum(int)'::regprocedure, 'mysum'::regproc::oid > 16384, \
                 to_regprocedure('mysum(integer)'), pg_get_function_identity_arguments(\
                 'mysum'::regproc), pg_get_function_result('mysum'::regproc), \
                 pg_get_function_arguments('mysum'::regproc)",
                "mysum(integer)|t|mysum(integer)|integer|integer|integer",
            ),
            (
                "SELECT obj_description('mysum'::regproc, 'pg_proc')",
                "sum it",
            ),
            // created order, as PG lists its catalogs
            (
                "SELECT string_agg(aggfnoid::text, ' ') FROM pg_aggregate \
                 WHERE aggfnoid::oid >= 16384",
                "mysum mysum2 myfin s1.agg3 oldstyle ssum mycount wavg cat catx",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `(name, type oid)` of each column of a RowDescription.
fn columns(msgs: &[PgMessage]) -> Vec<(String, u32)> {
    let t = msgs
        .iter()
        .find(|m| m.ty == b'T')
        .expect("a RowDescription");
    let n = u16::from_be_bytes([t.body[0], t.body[1]]);
    let mut p = 2;
    (0..n)
        .map(|_| {
            let end = p + t.body[p..].iter().position(|&b| b == 0).expect("a name");
            let name = String::from_utf8_lossy(&t.body[p..end]).into_owned();
            let oid = u32::from_be_bytes(t.body[end + 7..end + 11].try_into().expect("an oid"));
            p = end + 19;
            (name, oid)
        })
        .collect()
}

#[test]
fn a_call_is_named_and_typed_as_postgresql_names_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    let sql = "SELECT mysum(x), s1.agg3(x), myfin(x) FROM t";
    let want = [("mysum", 23), ("agg3", 23), ("myfin", 25)].map(|(n, o)| (String::from(n), o));
    let mut s = open(&addr);
    assert_eq!(columns(&query(&mut s, sql)), want);
    // Describe, before anything runs
    let mut parse = vec![0u8];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    send_msg(&mut s, b'P', &parse);
    send_msg(&mut s, b'D', b"S\0");
    send_msg(&mut s, b'S', &[]);
    assert_eq!(columns(&read_until_ready(&mut s)), want);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_aggregate_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    ok(
        &mut s,
        "CREATE FUNCTION add2t(int, int) RETURNS text LANGUAGE sql AS 'SELECT 1::text'",
    );
    ok(
        &mut s,
        "CREATE FUNCTION addb(bigint, int) RETURNS bigint LANGUAGE sql STRICT AS 'SELECT $1'",
    );
    ok(
        &mut s,
        "CREATE FUNCTION f1(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    for (sql, want) in [
        (
            "CREATE AGGREGATE mysum(int) (SFUNC = add2, STYPE = int)",
            "42723 function \"mysum\" already exists with same argument types",
        ),
        (
            "CREATE AGGREGATE bad1(int) (SFUNC = nosuch, STYPE = int)",
            "42883 function nosuch(integer, integer) does not exist",
        ),
        (
            "CREATE AGGREGATE bad2(int) (SFUNC = add2)",
            "42P13 aggregate stype must be specified",
        ),
        (
            "CREATE AGGREGATE bad3(int) (STYPE = int)",
            "42P13 aggregate sfunc must be specified",
        ),
        (
            "CREATE AGGREGATE bad4(text) (SFUNC = add2, STYPE = int)",
            "42883 function add2(integer, text) does not exist",
        ),
        (
            "CREATE AGGREGATE bad6(int) (SFUNC = add2, STYPE = int, INITCOND = 'x')",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
        (
            "CREATE AGGREGATE badret(int) (SFUNC = add2t, STYPE = int)",
            "42804 return type of transition function add2t is not integer",
        ),
        (
            "CREATE AGGREGATE bstrict(int) (SFUNC = addb, STYPE = bigint)",
            "42P13 must not omit initial value when transition function is strict and \
             transition type is not compatible with input type",
        ),
        (
            "CREATE AGGREGATE f1(int) (SFUNC = add2, STYPE = int)",
            "42723 function \"f1\" already exists with same argument types",
        ),
        (
            "CREATE OR REPLACE AGGREGATE f1(int) (SFUNC = add2, STYPE = int)",
            "42809 cannot change routine kind",
        ),
        (
            "DROP FUNCTION mysum(int)",
            "42809 \"mysum\" is an aggregate function",
        ),
        (
            "DROP AGGREGATE myfin(text)",
            "42883 aggregate myfin(text) does not exist",
        ),
        (
            "ALTER AGGREGATE mysum2(*) RENAME TO x",
            "42883 aggregate mysum2(*) does not exist",
        ),
        (
            "ALTER AGGREGATE mysum2(int) RENAME TO mysum",
            "42723 function mysum(integer) already exists in schema \"public\"",
        ),
        (
            "SELECT pg_get_functiondef('ssum'::regproc)",
            "42809 \"ssum\" is an aggregate function",
        ),
        (
            "COMMENT ON AGGREGATE nosuch(int) IS 'x'",
            "42883 aggregate nosuch(integer) does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    let mut s = open(&addr);
    // an INITCOND is not an expression: no caret
    let (_, _, position) = refused(
        &mut s,
        "CREATE AGGREGATE bad6(int) (SFUNC = add2, STYPE = int, INITCOND = 'x')",
    );
    assert_eq!(position, None);
    let msgs = query(
        &mut s,
        "CREATE AGGREGATE bad5(int) (SFUNC = add2, STYPE = int, FOO = 1)",
    );
    let warned: Vec<(String, String)> = msgs
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            (
                field(&m.body, b'V').unwrap_or_default(),
                field(&m.body, b'M').unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        warned,
        [(
            String::from("WARNING"),
            String::from("aggregate attribute \"foo\" not recognized")
        )]
    );
    let oid = one(&mut s, "SELECT 'mysum'::regproc::oid");
    ok(
        &mut s,
        "CREATE OR REPLACE AGGREGATE mysum(int) (SFUNC = add2, STYPE = int, INITCOND = '5')",
    );
    assert_eq!(
        one(&mut s, "SELECT mysum(x) FROM t WHERE x IS NOT NULL"),
        "13"
    );
    // the same aggregate, as on PG: its oid stays
    assert_eq!(one(&mut s, "SELECT 'mysum'::regproc::oid"), oid);
    // `pg_dump` reads the support functions with `public` off the path
    ok(&mut s, "SET search_path = ''");
    let sql = "SELECT aggtransfn FROM pg_aggregate WHERE aggfnoid = 'public.myfin'::regproc";
    assert_eq!(one(&mut s, sql), "public.add2");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_drop_follows_what_an_aggregate_depends_on() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in SETUP {
        notices(&mut s, sql);
    }
    notices(&mut s, "CREATE VIEW v AS SELECT mysum(x) FROM t");
    let refusal = |s: &mut _, sql| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        let get = |c| field(&e.body, c).unwrap_or_default();
        (get(b'C'), get(b'M'), get(b'D'))
    };
    assert_eq!(
        refusal(&mut s, "DROP FUNCTION add2(int, int)"),
        (
            String::from("2BP01"),
            String::from(
                "cannot drop function add2(integer,integer) because other objects depend on it"
            ),
            String::from(
                "function mysum(integer) depends on function add2(integer,integer)\n\
                 view v depends on function mysum(integer)\n\
                 function mysum2(integer) depends on function add2(integer,integer)\n\
                 function myfin(integer) depends on function add2(integer,integer)\n\
                 function s1.agg3(integer) depends on function add2(integer,integer)\n\
                 function oldstyle(integer) depends on function add2(integer,integer)"
            ),
        )
    );
    assert_eq!(
        refusal(&mut s, "DROP AGGREGATE mysum(int)"),
        (
            String::from("2BP01"),
            String::from("cannot drop function mysum(integer) because other objects depend on it"),
            String::from("view v depends on function mysum(integer)"),
        )
    );
    assert_eq!(
        refusal(&mut s, "DROP SCHEMA s1"),
        (
            String::from("2BP01"),
            String::from("cannot drop schema s1 because other objects depend on it"),
            String::from("function s1.agg3(integer) depends on schema s1"),
        )
    );
    let messages = |s: &mut _, sql| {
        notices(s, sql)
            .into_iter()
            .map(|(m, _)| m)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        messages(&mut s, "DROP AGGREGATE IF EXISTS nosuch(int)"),
        ["aggregate nosuch(pg_catalog.int4) does not exist, skipping"]
    );
    assert_eq!(
        messages(&mut s, "DROP AGGREGATE mysum(int) CASCADE"),
        ["drop cascades to view v"]
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION add2(int, int) CASCADE"),
        [(
            String::from("drop cascades to 4 other objects"),
            String::from(
                "drop cascades to function mysum2(integer)\n\
                 drop cascades to function myfin(integer)\n\
                 drop cascades to function s1.agg3(integer)\n\
                 drop cascades to function oldstyle(integer)"
            ),
        )]
    );
    assert_eq!(notices(&mut s, "DROP SCHEMA s1").len(), 0);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
             WHERE prokind = 'a' AND oid >= 16384"
        ),
        "cat,catx,mycount,ssum,wavg"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
