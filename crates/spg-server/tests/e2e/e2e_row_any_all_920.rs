//! 9.2.0 — a row constructor under ANY, ALL and SOME, over an array and over
//! a subquery; a VALUES list, TABLE, a WITH query and a parenthesized query
//! as the subquery of IN, ANY and ALL; `= ANY (ARRAY(SELECT ...))`. SPG
//! answered most with a syntax error. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_row_beside_an_array() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y'),(null,'z')", ""),
            ("select row(1,2) = any(array[row(1,2),row(3,4)])", "t"),
            ("select (1,2) = any(array[row(1,2),row(3,4)])", "t"),
            (
                "select (a,b) = any(array[row(1,'x'::text)]) from rr",
                "t\nf\nf",
            ),
            (
                "select (a,b) = any(select row(1,'x'::text)) from rr",
                "ERROR:  42601: subquery has too few columns",
            ),
            ("select (a,b) = any(select 1,'x'::text) from rr", "t\nf\nf"),
            (
                "select row(a,b) <> all(array[row(1,'x'::text)]) from rr",
                "f\nt\nt",
            ),
            (
                "select row(a,b) < some(array[row(2,'x'::text)]) from rr",
                "t\nf\nf",
            ),
            (
                "select row(a,b) = any(null::record[]) from rr",
                "NULL\nNULL\nNULL",
            ),
            ("select row(a) = any(array[row(1)]) from rr", "t\nf\nf"),
            ("select row(1,2) = any('{}')", "f"),
            (
                "select row(1,2) = any(array[1])",
                "ERROR:  42883: operator does not exist: record = integer",
            ),
            (
                "select row(1,2) = 1",
                "ERROR:  42883: operator does not exist: record = integer",
            ),
            ("select row(1,2) = any(array[null::record])", "NULL"),
            (
                "select rr = any(array[row(1,'x'::text)]) from rr",
                "t\nf\nf",
            ),
            ("select rr = any(array[rr]) from rr", "t\nt\nt"),
            (
                "select array[row(a,b)] @> array[row(a,b)] from rr",
                "t\nt\nt",
            ),
            (
                "select array[row(a,b)] <@ array[row(a,b),row(1,'x'::text)] from rr",
                "t\nt\nt",
            ),
            (
                "select array[row(a,b)] && array[row(1,'x'::text)] from rr",
                "t\nf\nf",
            ),
            ("select array[rr] @> array[rr] from rr", "t\nt\nt"),
            ("select array[row(1,2)] @> array[null::record]", "f"),
            ("select array[row(1,2)] && null", "NULL"),
            (
                "select array_position(array[row(1,2),row(3,4)], row(3,4))",
                "2",
            ),
            (
                "select array_remove(array[row(1,2),row(3,4)], row(3,4))",
                "{\"(1,2)\"}",
            ),
            (
                "select array_replace(array[row(1,2),row(3,4)], row(3,4), row(5,6))",
                "{\"(1,2)\",\"(5,6)\"}",
            ),
            (
                "select array_position(array[row(1,2)], row(1,2::bigint))",
                "ERROR:  42804: cannot compare dissimilar column types bigint and integer at record column 2",
            ),
            ("select row(1,2) = row(1,2::bigint)", "t"),
            ("select row(1,2) in (row(1,2::bigint))", "t"),
            ("select row(1,'x') = row(1,'x')", "t"),
            (
                "select array_agg(distinct row(a,b)) from rr",
                "{\"(1,x)\",\"(2,y)\",\"(,z)\"}",
            ),
            (
                "select x from (values (row(1,2)),(row(3,4))) v(x) where x = any(array[row(1,2)])",
                "(1,2)",
            ),
        ],
    );
}

#[test]
fn a_row_beside_a_subquery() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y'),(null,'z')", ""),
            ("select (a,b) = any(select 1,'x'::text) from rr", "t\nf\nf"),
            (
                "select (a,b) < any(select 2,'a'::text) from rr",
                "t\nf\nNULL",
            ),
            ("select (a,b) <> any(select a,b from rr) from rr", "t\nt\nt"),
            (
                "select (a,b) >= all(select a,b from rr where a is not null) from rr",
                "f\nt\nNULL",
            ),
            (
                "select (a,b) < all(select a,b from rr where false) from rr",
                "t\nt\nt",
            ),
            (
                "select (a,b) < some(select r2.a, r2.b from rr r2 where r2.a > rr.a) from rr",
                "t\nf\nf",
            ),
            (
                "select (a,b) <> all(select r2.a, r2.b from rr r2 where r2.a > rr.a) from rr",
                "t\nt\nt",
            ),
            (
                "select (a,b) <> any(select r2.a, r2.b from rr r2 where r2.a >= rr.a) from rr",
                "t\nf\nf",
            ),
            ("select row(a) < any(select 2) from rr", "t\nf\nNULL"),
            (
                "select (a,b) = any(select 1) from rr",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select (a,b) = any(select 1,2,3) from rr",
                "ERROR:  42601: subquery has too many columns",
            ),
            (
                "select (a,b) < any(select 1) from rr",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select (a,b) in (select 1) from rr",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select (a,b) in (select 1,2,3) from rr",
                "ERROR:  42601: subquery has too many columns",
            ),
            (
                "select (a,b) = (select 1) from rr",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select (a,b) = (select 1,'x'::text,3) from rr",
                "ERROR:  42601: subquery has too many columns",
            ),
            (
                "select count(*) from rr where (a,b) = any(select a,b from rr)",
                "2",
            ),
            (
                "select count(*) from rr where (a,b) < any(array[row(2,'a'::text)])",
                "1",
            ),
            (
                "select (a,b) < any(values (1,'q'::text),(2,'r')) from rr",
                "t\nf\nNULL",
            ),
            (
                "select a from rr where (a,b) >= any(with w as (select 2 x, 'y'::text y) select x, y from w)",
                "2",
            ),
        ],
    );
}

#[test]
fn any_query_is_a_subquery() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y'),(null,'z')", ""),
            ("select 1 = any(values (1),(2))", "t"),
            ("select 1 < all(values (1),(2))", "f"),
            (
                "select (a,b) in (values (1,'x'::text),(2,'r')) from rr",
                "t\nf\nf",
            ),
            ("select a in (values (1),(2)) from rr", "t\nt\nNULL"),
            ("select (a,b) = (values (1,'x'::text)) from rr", "t\nf\nf"),
            ("select 1 = any((select 1))", "t"),
            ("select (1,2) in ((select 1,2))", "t"),
            (
                "select (1,2) in (with w as (select 1 x,2 y) select * from w)",
                "t",
            ),
            (
                "select (1,2) not in (select 1)",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select (1,2) in (select 1 union select 2)",
                "ERROR:  42601: subquery has too few columns",
            ),
            (
                "select 1 in (select 1,2)",
                "ERROR:  42601: subquery has too many columns",
            ),
            (
                "select 1 = any(select 1,2)",
                "ERROR:  42601: subquery has too many columns",
            ),
            ("select rr from rr order by rr", "(1,x)\n(2,y)\n(,z)"),
            ("select rr from rr order by rr desc", "(,z)\n(2,y)\n(1,x)"),
            (
                "select array_agg(rr order by rr) from rr",
                "{\"(1,x)\",\"(2,y)\",\"(,z)\"}",
            ),
            ("select max(rr), min(rr) from rr", "(,z)|(1,x)"),
            ("select array[null::record] = array[null::record]", "t"),
            ("select array[null::record]", "{NULL}"),
            (
                "select array[row(1,2), null::record] @> array[row(1,2)]",
                "t",
            ),
        ],
    );
}

#[test]
fn any_of_an_array_subquery() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y')", ""),
            ("select 1 = any(array(select a from rr))", "t"),
            ("select 3 = any(array(select a from rr))", "f"),
            ("select 1 = any(array(select a from rr where false))", "f"),
            ("select 1 <> all(array(select a from rr where false))", "t"),
            ("select 1 = any(array(select array[a,5] from rr))", "t"),
            (
                "select a, a = any(array(select r2.a from rr r2 where r2.a >= rr.a)) from rr",
                "1|t\n2|t",
            ),
            (
                "select a, a = any(array(select r2.a from rr r2 where r2.a > rr.a)) from rr",
                "1|f\n2|f",
            ),
            ("select rr = any(array(select rr from rr)) from rr", "t\nt"),
            (
                "select row(1,'x'::text) = any(array(select rr from rr)) from rr",
                "t\nt",
            ),
            (
                "select row(1,'x'::text) = any(array(select row(a,b) from rr)) from rr",
                "t\nt",
            ),
            (
                "select row(a,b) = any(array(select row(r2.a,r2.b) from rr r2 where r2.a > rr.a)) from rr",
                "f\nf",
            ),
            ("select array(select 1 where false)", "{}"),
            ("select (array(select rr from rr))[1].b", "x"),
            ("select pg_typeof(array(select rr from rr))", "rr[]"),
            ("select a in (values (1),(5)) from rr", "t\nf"),
            ("select (a,b) in (values (1,'x'),(5,'q')) from rr", "t\nf"),
            ("delete from rr where a in (values (2))", ""),
            ("select * from rr", "1|x"),
            ("select 1 in ((select 1) union (select 2))", "t"),
            ("select 1 in ((select 1), 2)", "t"),
            ("select 1 in ((select 1) + 0)", "t"),
            ("select 1 in (((select 1)))", "t"),
            ("select 2 in (((select 1) + 1))", "t"),
        ],
    );
}
