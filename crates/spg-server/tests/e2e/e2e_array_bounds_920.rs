//! 9.2.0 — arrays whose subscripts do not start at 1, as PostgreSQL 18.6
//! has them: `'[0:1]={1,2}'::int[]` is read, kept in a column through a
//! restart and a checkpoint, written back with its dimensions, compared
//! with its bounds, and subscripted from 0. SPG refused every literal with
//! dimensions as malformed. Answers and errors are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{err_detail, ok, q, unique_dir};

const CASES: &[(&str, &str)] = &[
    ("select '[0:1]={1,2}'::int[]::text", "[0:1]={1,2}"),
    ("select '[-2:0]={7,8,9}'::int[]::text", "[-2:0]={7,8,9}"),
    ("select '[3]={1,2,3}'::int[]::text", "{1,2,3}"),
    ("select '[1:2]={1,2}'::int[]::text", "{1,2}"),
    ("select ' [0:1]={1,2}'::int[]::text", "[0:1]={1,2}"),
    ("select '[0:1] = {1,2}'::int[]::text", "[0:1]={1,2}"),
    ("select '[0:1]= {1,2} '::int[]::text", "[0:1]={1,2}"),
    ("select '[0:0]={NULL}'::int[]::text", "[0:0]={NULL}"),
    (
        "select '[-2147483648:-2147483647]={1,2}'::int[]::text",
        "[-2147483648:-2147483647]={1,2}",
    ),
    (
        "select concat_ws('|', ('[0:1]={1,2}'::int[])[0], ('[0:1]={1,2}'::int[])[1], ('[0:1]={1,2}'::int[])[2], ('[0:1]={1,2}'::int[])[-1])",
        "1|2",
    ),
    (
        "select concat_ws('|', array_lower('[0:1]={1,2}'::int[],1), array_upper('[0:1]={1,2}'::int[],1), array_dims('[0:1]={1,2}'::int[]), array_length('[0:1]={1,2}'::int[],1), array_ndims('[0:1]={1,2}'::int[]), cardinality('[0:1]={1,2}'::int[]))",
        "0|1|[0:1]|2|1|2",
    ),
    (
        "select concat_ws('|', array_upper('[-3:-2]={1,2}'::int[],1), array_lower('[-3:-2]={1,2}'::int[],2), array_length('[-3:-2]={1,2}'::int[],2), 'x')",
        "-2|x",
    ),
    (
        "select concat_ws('|', '[0:1]={1,2}'::int[] = '{1,2}'::int[], '[0:1]={1,2}'::int[] < '{1,2}'::int[], '[0:1]={1,2}'::int[] > '{1,2}'::int[], '[0:1]={1,2}'::int[] = '[0:1]={1,2}'::int[], '[0:1]={1,2}'::int[] is distinct from '{1,2}'::int[], '[1:2]={1,2}'::int[] = '{1,2}'::int[])",
        "f|t|f|t|t|t",
    ),
    (
        "select concat_ws('|', '[0:2]={1,2,3}'::int[] > '{1,2}'::int[], '[5:5]={1}'::int[] < '{2}'::int[])",
        "t|t",
    ),
    (
        "select string_agg(x::text, ',') from unnest('[0:1]={1,2}'::int[]) x",
        "1,2",
    ),
    ("select ('[0:1]={1,2}'::int[]::text[])::text", "[0:1]={1,2}"),
    (
        "select ('[0:1]={1,2}'::int[]::bigint[])::text",
        "[0:1]={1,2}",
    ),
    ("select ('[0:1]={1,2}'::text[]::int[])::text", "[0:1]={1,2}"),
    ("select '[3:4]={a,b}'::text[]::text", "[3:4]={a,b}"),
    (
        "select concat_ws('|', ('[0:3]={1,2,3,4}'::int[])[1:2], ('[0:3]={1,2,3,4}'::int[])[:1], ('[5:6]={a,b}'::text[])[5:5], ('[5:6]={a,b}'::text[])[6:], ('[5:6]={a,b}'::text[])[1:5])",
        "{2,3}|{1,2}|{a}|{b}|{a}",
    ),
    (
        "select concat_ws('|', '[0:1]={1.5,2}'::numeric[], '[0:1]={2020-01-01,2020-01-02}'::date[], '[5:5]={t}'::bool[], '[0:1]={x,NULL}'::varchar[], '[2:3]={1.5,2}'::float8[], '[0:0]={\"a b\"}'::text[])",
        "[0:1]={1.5,2}|[0:1]={2020-01-01,2020-01-02}|[5:5]={t}|[0:1]={x,NULL}|[2:3]={1.5,2}|[0:0]={\"a b\"}",
    ),
    ("select array_to_string('[0:1]={1,2}'::int[], ',')", "1,2"),
    ("select pg_typeof('[0:1]={1,2}'::int[])::text", "integer[]"),
    ("select 1 = any('[0:1]={1,2}'::int[])", "t"),
    (
        "select '[0:2]={1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:2]={1,2}\" DETAIL: Specified array dimensions do not match array contents.",
    ),
    (
        "select '[2:1]={}'::int[]",
        "ERR:2202E upper bound cannot be less than lower bound",
    ),
    (
        "select '[0:1]={}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:1]={}\" DETAIL: Specified array dimensions do not match array contents.",
    ),
    (
        "select '[0:1]{1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:1]{1,2}\" DETAIL: Missing \"=\" after array dimensions.",
    ),
    (
        "select '[0:1={1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:1={1,2}\" DETAIL: Missing \"]\" after array dimensions.",
    ),
    (
        "select '[a:1]={1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[a:1]={1,2}\" DETAIL: \"[\" must introduce explicitly-specified array dimensions.",
    ),
    (
        "select '[0:]={1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:]={1,2}\" DETAIL: Missing array dimension value.",
    ),
    (
        "select '[0:1]='::int[]",
        "ERR:22P02 malformed array literal: \"[0:1]=\" DETAIL: Array contents must start with \"{\".",
    ),
    (
        "select '[0:1]={1,2}x'::int[]",
        "ERR:22P02 malformed array literal: \"[0:1]={1,2}x\" DETAIL: Junk after closing right brace.",
    ),
    (
        "select '[2147483647:2147483648]={1,2}'::int[]",
        "ERR:54000 array bound is out of integer range",
    ),
    (
        "select '[2147483647:2147483647]={1}'::int[]",
        "ERR:54000 array upper bound is too large: 2147483647",
    ),
    (
        "select '  [ 0 : 1 ] = {1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"  [ 0 : 1 ] = {1,2}\" DETAIL: \"[\" must introduce explicitly-specified array dimensions.",
    ),
    (
        "select '[0:1]={1,x}'::int[]",
        "ERR:22P02 invalid input syntax for type integer: \"x\"",
    ),
    (
        "select '[0:1][0:1]={1,2}'::int[]",
        "ERR:22P02 malformed array literal: \"[0:1][0:1]={1,2}\" DETAIL: Specified array dimensions do not match array contents.",
    ),
    // the array functions over a shaped array
    (
        "select concat_ws('|', array_append('[0:2]={3,1,2}'::int[], 9), array_prepend(9, '[0:2]={3,1,2}'::int[]), array_cat('[0:2]={3,1,2}'::int[], '{7}'::int[]), array_cat('{7}'::int[], '[0:2]={3,1,2}'::int[]))",
        "[0:3]={3,1,2,9}|[0:3]={9,3,1,2}|[0:3]={3,1,2,7}|{7,3,1,2}",
    ),
    (
        "select concat_ws('|', '[0:2]={3,1,2}'::int[] || 9, 9 || '[0:2]={3,1,2}'::int[], '[0:2]={3,1,2}'::int[] || '[0:2]={3,1,2}'::int[], '{}'::int[] || '[3:3]={1}'::int[], array_cat('{}'::int[], '[3:3]={1}'::int[]))",
        "[0:3]={3,1,2,9}|[0:3]={9,3,1,2}|[0:5]={3,1,2,3,1,2}|[3:3]={1}|[3:3]={1}",
    ),
    (
        "select concat_ws('|', array_remove('[0:2]={3,1,2}'::int[], 1), array_replace('[0:2]={3,1,2}'::int[], 1, 5), array_remove('[0:0]={1}'::int[], 1), array_position('[0:2]={3,1,2}'::int[], 1), array_positions('[0:2]={3,1,2}'::int[], 1))",
        "[0:1]={3,2}|[0:2]={3,5,2}|{}|1|{1}",
    ),
    (
        "select concat_ws('|', '[0:2]={3,1,2}'::int[] @> '{1}', '[0:2]={3,1,2}'::int[] && '{1}', '{1,2,3}' <@ '[0:2]={3,1,2}'::int[], 1 = all('[0:2]={3,1,2}'::int[]))",
        "t|t|t|f",
    ),
    (
        "select concat_ws('|', array_fill(7, array[3], array[2]), array_fill(7, array[2], array[1]), trim_array('[0:2]={3,1,2}'::int[], 1), array_reverse('[5:6]={1,2}'::int[]), array_sort('[-1:1]={c,a,b}'::text[]))",
        "[2:4]={7,7,7}|{7,7}|{3,1}|[5:6]={2,1}|[-1:1]={a,b,c}",
    ),
    (
        "select string_agg(s::text, ',') from generate_subscripts('[0:2]={3,1,2}'::int[], 1) s",
        "0,1,2",
    ),
    (
        "select string_agg(s::text, ',') from generate_subscripts('[0:2]={3,1,2}'::int[], 1, true) s",
        "2,1,0",
    ),
    (
        "select string_agg(s::text, ',') from (select generate_subscripts('[-1:0]={b,a}'::text[], 1) s) x",
        "-1,0",
    ),
    (
        "select string_agg(s::text, ',') from (select generate_subscripts('1 2'::int2vector, 1) s) x",
        "0,1",
    ),
    (
        "select count(*) from (select generate_subscripts('[0:2]={3,1,2}'::int[], 2)) x",
        "0",
    ),
    (
        "select concat_ws('|', to_json('[0:2]={3,1,2}'::int[]), to_jsonb('[0:2]={3,1,2}'::int[]), array_to_json('[-1:0]={b,a}'::text[]), format('%s', '[0:2]={3,1,2}'::int[]))",
        "[3,1,2]|[3, 1, 2]|[\"b\",\"a\"]|[0:2]={3,1,2}",
    ),
    (
        "select concat_ws('|', min(x), max(x), count(distinct x)) from (values ('[0:2]={3,1,2}'::int[]), ('{3,1,2}'::int[]), ('[0:2]={3,1,2}'::int[])) s(x)",
        "[0:2]={3,1,2}|{3,1,2}|2",
    ),
    (
        "select string_agg(x::text, ';' order by x) from (values ('[0:2]={3,1,2}'::int[]), ('{3,1,2}'::int[]), ('[5:5]={1}'::int[])) s(x)",
        "[5:5]={1};[0:2]={3,1,2};{3,1,2}",
    ),
    // an array column of json_to_record takes the JSON array element by element;
    // JSON's own brackets are no array text
    (
        "select * from jsonb_to_record('{\"c\":[\"a\\\"b\",null,\"x,y\",\"\",[\"q\"]]}') as t(c text[])",
        "{\"a\\\"b\",NULL,\"x,y\",\"\",\"[\\\"q\\\"]\"}",
    ),
    (
        "select * from jsonb_to_record('{\"c\":[[1,2],[3,4]]}') as t(c int[])",
        "{{1,2},{3,4}}",
    ),
    (
        "select * from jsonb_to_record('{\"c\":\"{1,2}\"}') as t(c int[])",
        "{1,2}",
    ),
    (
        "select * from jsonb_to_record('{\"c\":[]}') as t(c int[])",
        "{}",
    ),
    (
        "select (c is null)::text from jsonb_to_record('{\"c\":null}') as t(c int[])",
        "true",
    ),
    (
        "select * from jsonb_to_record('{\"c\":[true,1.5]}') as t(c text[])",
        "{true,1.5}",
    ),
    (
        "select * from json_to_record('{\"c\":[1, 2]}') as t(c int[])",
        "{1,2}",
    ),
    (
        "select string_agg(c::text, ';') from jsonb_to_recordset('[{\"c\":[1]},{\"c\":[2,3]}]') as t(c bigint[])",
        "{1};{2,3}",
    ),
    (
        "select * from jsonb_to_record('{\"a\":1,\"c\":[1,2]}') as t(a int, c numeric[])",
        "1|{1,2}",
    ),
    (
        "select '[1,2]'::int[]",
        "ERR:22P02 malformed array literal: \"[1,2]\" DETAIL: Missing \"]\" after array dimensions.",
    ),
    (
        "select '[1,2]'::text[]",
        "ERR:22P02 malformed array literal: \"[1,2]\" DETAIL: Missing \"]\" after array dimensions.",
    ),
];

#[test]
fn an_array_keeps_the_bounds_its_text_gives() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let mut wrong = Vec::new();
    for (sql, want) in CASES {
        let got = match want.strip_prefix("ERR:") {
            Some(_) => {
                let (msg, detail) = err_detail(&mut s, sql);
                if detail.is_empty() {
                    format!("ERR:{msg}")
                } else {
                    format!("ERR:{msg} DETAIL: {detail}")
                }
            }
            None => q(&mut s, sql).map_or_else(|e| format!("ERR:{e}"), |r| r.join("|")),
        };
        if got != *want {
            wrong.push(format!("{sql}\n  got  {got}\n  want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // a catalog vector's array counts from 0, as its subscripts do
    ok(
        &mut s,
        "CREATE FUNCTION f2(int, text) RETURNS int LANGUAGE sql AS 'select 1'",
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT concat_ws('|', proargtypes::oid[], proargtypes::regtype[], \
             (proargtypes::oid[])[0], array_lower(proargtypes::oid[], 1), proargtypes::text, \
             (proargtypes::int[])::text) FROM pg_proc WHERE proname = 'f2'"
        ),
        ["[0:1]={23,25}|[0:1]={integer,text}|23|0|23 25|[0:1]={23,25}"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT concat_ws('|', '1 2'::int2vector::int2[], '23 25'::oidvector::oid[], \
             ''::oidvector::oid[], array_lower(''::oidvector::oid[], 1), \
             '1 2'::int2vector::int[], ('23 25'::oidvector::oid[])[1:1], \
             '23 25'::oidvector::oid[] = '{23,25}'::oid[])"
        ),
        ["[0:1]={1,2}|[0:1]={23,25}|{}|0|[0:1]={1,2}|{25}|f"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT concat_ws('|', array_dims(''::oidvector::oid[]), \
             array_ndims(''::oidvector::oid[]), array_length(''::oidvector::oid[], 1), \
             cardinality(''::oidvector::oid[]), array_upper(''::oidvector::oid[], 1), \
             ''::oidvector::oid[] = '{}'::oid[], 'x')"
        ),
        ["[0:-1]|1|0|0|-1|f|x"]
    );
    for sql in [
        "CREATE TABLE ab (id int, a int[] DEFAULT '[0:1]={7,8}', t text[], n numeric[])",
        "INSERT INTO ab VALUES (1, '[0:1]={1,2}', '[-1:0]={x,y}', '[3:3]={1.5}'), \
         (2, '{1,2}', '{x,y}', '{1.5}'), (3, '[2:4]={1,2,3}', NULL, NULL)",
        "INSERT INTO ab (id) VALUES (4)",
    ] {
        ok(&mut s, sql);
    }
    drop(s);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "SELECT concat_ws('|', id, a, t, n, a[0], array_lower(a, 1)) FROM ab ORDER BY id"
            ),
            [
                "1|[0:1]={1,2}|[-1:0]={x,y}|[3:3]={1.5}|1|0",
                "2|{1,2}|{x,y}|{1.5}|1",
                "3|[2:4]={1,2,3}|2",
                "4|[0:1]={7,8}|7|0",
            ]
        );
        // a set-returning call beside a FROM counts from each row's own bound
        assert_eq!(
            ok(
                s,
                "SELECT string_agg(g::text, ',' ORDER BY id, g) FROM \
                 (SELECT id, generate_subscripts(a, 1) g FROM ab WHERE id IN (1, 2)) x"
            ),
            ["0,1,1,2"]
        );
        assert_eq!(
            ok(s, "SELECT string_agg(id::text, ',' ORDER BY a, id) FROM ab"),
            ["1,2,3,4"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT string_agg(id::text, ',') FROM ab WHERE a = '[0:1]={1,2}'"
            ),
            ["1"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT column_default FROM information_schema.columns \
                   WHERE table_name = 'ab' AND column_name = 'a'"
            ),
            ["'[0:1]={7,8}'::integer[]"]
        );
    });
    drop(crate::common::ChildGuard(child));
}
