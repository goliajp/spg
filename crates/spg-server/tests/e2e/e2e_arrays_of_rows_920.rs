//! 9.2.0 — an array of rows holds rows: `array_agg` of records or of a
//! relation's rows, and a column of a composite type's array, which SPG kept
//! as text. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn array_agg_of_records() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y')", ""),
            ("create type pq as (a int, b text)", ""),
            ("create temp table tq (p pq)", ""),
            ("insert into tq values (row(1,'x'))", ""),
            (
                "select pg_typeof(array_agg(rr)), pg_typeof((array_agg(rr))[1]) from rr",
                "rr[]|rr",
            ),
            ("select array_agg(rr) from rr", "{\"(1,x)\",\"(2,y)\"}"),
            ("select (array_agg(rr))[1].b from rr", "x"),
            (
                "select pg_typeof(array_agg(p)), (array_agg(p))[1].a from tq",
                "pq[]|1",
            ),
            ("select pg_typeof(array(select row(1,2)))", "record[]"),
            (
                "select array(select row(1,2) union all select row(3,null))",
                "{\"(1,2)\",\"(3,)\"}",
            ),
            (
                "select array_agg(row(a,b) order by a desc) from rr",
                "{\"(2,y)\",\"(1,x)\"}",
            ),
            (
                "select array_agg(row(a,b)) filter (where a > 5) from rr",
                "NULL",
            ),
            (
                "select (array_agg(row(a,b)))[2] = row(2,'y'::text) from rr",
                "t",
            ),
            ("select unnest(array_agg(row(a,b))) from rr", "(1,x)\n(2,y)"),
            (
                "select row_to_json((array_agg(rr))[1]) from rr",
                "{\"a\":1,\"b\":\"x\"}",
            ),
            (
                "select array_to_json(array_agg(rr)), to_jsonb(array_agg(rr)) from rr",
                "[{\"a\":1,\"b\":\"x\"},{\"a\":2,\"b\":\"y\"}]|[{\"a\": 1, \"b\": \"x\"}, {\"a\": 2, \"b\": \"y\"}]",
            ),
            (
                "select array_agg(row(a,b)) over (order by a) from rr",
                "{\"(1,x)\"}\n{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select array_length(array_agg(rr),1), cardinality(array_agg(rr)) from rr",
                "2|2",
            ),
            (
                "select array_to_string(array_agg(rr), ';') from rr",
                "(1,x);(2,y)",
            ),
            (
                "select array_agg(distinct row(a,b)) from rr",
                "{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select array_agg(x) from (select row(a,b) x from rr) s",
                "{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select array_agg(rr)::text from rr",
                "{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select array_agg(rr) = array(select rr from rr) from rr",
                "t",
            ),
            ("select rr = any(array(select rr from rr)) from rr", "t\nt"),
            ("select array_agg(null::record)", "{NULL}"),
            (
                "select json_agg(array[row(1,2)])",
                "[[{\"f1\":1,\"f2\":2}]]",
            ),
            ("select array_agg(array[row(1,2)])", "{{\"(1,2)\"}}"),
        ],
    );
}

#[test]
fn a_column_of_rows() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("select 1=any(array[[1,2],[3,4]])", "t"),
            ("select 1 = any('{{1,2}}'::int[])", "t"),
            ("select 'a'=any('{{a,b}}'::text[])", "t"),
            ("select 1=any('[0:1]={1,2}'::int[])", "t"),
            ("create type pq as (a int, b text)", ""),
            ("create temp table ta (x pq[], k int)", ""),
            ("insert into ta values (array[row(1,'x')::pq, null], 1)", ""),
            (
                "insert into ta select array_agg(v), 2 from (select row(5,'a b')::pq v) s",
                "",
            ),
            ("insert into ta values (array[row(7,'q')]::pq[], 3)", ""),
            (
                "select x, x[1].b, x[1] from ta order by k",
                "{\"(1,x)\",NULL}|x|(1,x)\n{\"(5,\\\"a b\\\")\"}|a b|(5,\"a b\")\n{\"(7,q)\"}|q|(7,q)",
            ),
            ("update ta set x = x || row(9,'z')::pq where k = 2", ""),
            (
                "select x, array_length(x,1), x @> array[row(9,'z')::pq], x = x, row(5,'a b')::pq = any(x) from ta order by k",
                "{\"(1,x)\",NULL}|2|f|t|NULL\n{\"(5,\\\"a b\\\")\",\"(9,z)\"}|2|t|t|t\n{\"(7,q)\"}|1|f|t|f",
            ),
            (
                "select unnest(x) from ta order by k",
                "(1,x)\nNULL\n(5,\"a b\")\n(9,z)\n(7,q)",
            ),
            (
                "select (unnest(x)).b from ta order by k",
                "x\nNULL\na b\nz\nq",
            ),
        ],
    );
}

#[test]
fn operators_over_a_column_of_rows() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y')", ""),
            ("create type pq as (a int, b text)", ""),
            ("create temp table ta (x pq[], k int)", ""),
            ("insert into ta values (array[row(1,'x')::pq, null], 1)", ""),
            (
                "select 'q8', rr = any(array(select rr from rr)) from rr",
                "q8|t\nq8|t",
            ),
            (
                "select 'q8b', rr, array(select rr from rr) from rr",
                "q8b|(1,x)|{\"(1,x)\",\"(2,y)\"}\nq8b|(2,y)|{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select 'q8c', rr = any(array(select rr from rr order by a)) from rr",
                "q8c|t\nq8c|t",
            ),
            (
                "select 'q8d', rr = any((select array_agg(rr) from rr)::rr[]) from rr",
                "q8d|t\nq8d|t",
            ),
            (
                "select x || row(9,'z')::pq from ta",
                "{\"(1,x)\",NULL,\"(9,z)\"}",
            ),
            (
                "select row(9,'z')::pq || x from ta",
                "{\"(9,z)\",\"(1,x)\",NULL}",
            ),
            ("select x || x from ta", "{\"(1,x)\",NULL,\"(1,x)\",NULL}"),
            (
                "select x || array[row(9,'z')::pq] from ta",
                "{\"(1,x)\",NULL,\"(9,z)\"}",
            ),
            (
                "select array_append(x, row(9,'z')::pq) from ta",
                "{\"(1,x)\",NULL,\"(9,z)\"}",
            ),
            ("update ta set x = x || row(9,'z')::pq", ""),
            ("select x from ta", "{\"(1,x)\",NULL,\"(9,z)\"}"),
            ("update ta set x[2] = row(4,'r')::pq", ""),
            ("select x from ta", "{\"(1,x)\",\"(4,r)\",\"(9,z)\"}"),
            ("update ta set x[2].b = 'upd'", ""),
            (
                "select x, x[1:2], array_position(x, row(9,'z')::pq) from ta",
                "{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}|{\"(1,x)\",\"(4,upd)\"}|3",
            ),
            (
                "select array_remove(x, row(9,'z')::pq), array_to_string(x, '|'), x::text, to_json(x), cardinality(x) from ta",
                "{\"(1,x)\",\"(4,upd)\"}|(1,x)|(4,upd)|(9,z)|{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}|[{\"a\":1,\"b\":\"x\"},{\"a\":4,\"b\":\"upd\"},{\"a\":9,\"b\":\"z\"}]|3",
            ),
            (
                "select x is null, x = '{}', x <> '{}'::pq[] from ta",
                "f|f|t",
            ),
            (
                "select count(distinct x), max(x) from ta",
                "1|{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}",
            ),
            (
                "select x from ta order by x",
                "{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}",
            ),
            (
                "select x from ta group by x",
                "{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}",
            ),
            (
                "select * from ta t1 join ta t2 on t1.x = t2.x",
                "{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}|1|{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}|1",
            ),
            (
                "select x from ta where x = '{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}'",
                "{\"(1,x)\",\"(4,upd)\",\"(9,z)\"}",
            ),
            (
                "select x = '{\"(1,x)\"}' , '{\"(1,x)\"}' = x from ta",
                "f|f",
            ),
            ("select array[row(1,2)] = '{}'", "f"),
            (
                "select array[row(1,2)] || row(3,4), row(0,0)||array[row(1,2)]",
                "{\"(1,2)\",\"(3,4)\"}|{\"(0,0)\",\"(1,2)\"}",
            ),
        ],
    );
}

/// The types a client is told: 2287 is `record[]`, 2249 `record`.
#[test]
fn the_types_a_client_is_told() {
    use crate::e2e_array_type_oids_v7400::column_type_oids;
    use crate::e2e_range_arrays_920::described_oids;
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        ("select array[row(1,2)]", 2287),
        ("select array_agg(row(1,2))", 2287),
        ("select array[row(1,2)] || row(3,4)", 2287),
        ("select (array[row(1,2)])[1]", 2249),
        ("select null::record", 2249),
        ("select array_append(array[row(1,2)], row(1,3))", 2287),
        ("select array[null::record]", 2287),
        ("select x from (select array[row(1,2)] x) s", 2287),
    ] {
        assert_eq!(described_oids(&mut s, sql), [want], "{sql}");
        assert_eq!(column_type_oids(&mut s, sql), [want], "{sql}");
    }
}
