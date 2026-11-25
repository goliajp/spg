//! 9.2.0 — two records are compared field by field, a field's type on one
//! side being its type on the other; a field left `unknown` has no equality.
//! SPG compared the values alone. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_array_beside_a_row_of_a_table() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x')", ""),
            (
                "select array[row(1,'x')] = array[row(1,'x'::text)]",
                "ERROR:  42804: cannot compare dissimilar column types unknown and text at record column 2",
            ),
            (
                "select array[row(a,b)] = array[row(1,'x'::text)] from rr",
                "t",
            ),
            (
                "select array[row(a,b)] = array[row(1,'x')] from rr",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select array[row(a,b)] = array[row(1::bigint,'x'::text)] from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            (
                "select array[row(a,b)] = array[row(a::bigint,b)] from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
        ],
    );
}

#[test]
fn the_elements_compared() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("create temp table r0 (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y')", ""),
            ("select array[row(a,b)] = array[row(1,'x')] from r0", ""),
            (
                "select array[row(a,b)] = array[row(1,'x')] from rr where false",
                "",
            ),
            ("select array[row(a,b)] = array[row(5,'x')] from rr", "f\nf"),
            (
                "select array[row(a,b)] = array[row(5,'x'),row(2,'y')] from rr",
                "f\nf",
            ),
            (
                "select array[row(a,b),row(1,2)] = array[row(1,b),row(1,2::bigint)] from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select array[row(a,b)] < array[row(1,'x')] from rr",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select array[row(a,b)] is distinct from array[row(1,'x')] from rr",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select array[row(a,b)] <> array[row(1,'x')] from rr",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select array[row(a,b)] = array[row(a)] from rr",
                "ERROR:  42804: cannot compare record types with different numbers of columns",
            ),
            (
                "select array[row(a,b)] = array[null::record] from rr",
                "f\nf",
            ),
            (
                "select array[row(a,b)] @> array[row(1,'x')] from rr",
                "ERROR:  42804: cannot compare dissimilar column types unknown and text at record column 2",
            ),
            (
                "select array[row(a,b)] && array[row(1::bigint,b)] from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            (
                "select row(a,b) = any(array[row(1::bigint,'x'::text)]) from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            (
                "select x = y from (select array[row(a,b)] x, array[row(a::bigint,b)] y from rr) s",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            (
                "select x = y from (select array[row(a,b)] x, array[row(a,b)] y from rr) s",
                "t\nt",
            ),
            (
                "select count(*) from rr where array[row(a,b)] = array[row(1,'x')]",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select array[row(a,null)] = array[row(1,null)] from rr",
                "ERROR:  42883: could not identify an equality operator for type unknown",
            ),
            (
                "select array[row(a,null)] = array[row(1,null::text)] from rr",
                "ERROR:  42804: cannot compare dissimilar column types unknown and text at record column 2",
            ),
            ("select array[row(1,'x')] = array[row(2,'x')]", "f"),
            ("select array[row(1,'x')] = array[row(2,'x'::text)]", "f"),
            ("select array[row(1,2)] = array[row(2,2::bigint)]", "f"),
            (
                "select array[row(1,2)] = array[row(1,2::bigint),row(1,2)]",
                "f",
            ),
            (
                "select array[row(1,2)] = array[row(1,2::bigint)] from rr where false",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select array[row(1,2)] < array[row(1,2::bigint)]",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select array[row(1,'x')] < array[row(1,'y')]",
                "ERROR:  42883: could not identify a comparison function for type unknown",
            ),
            (
                "select array[row(1,2)] = array[row(1)]",
                "ERROR:  42804: cannot compare record types with different numbers of columns",
            ),
            ("select array[row(1,2)] = array[row(2)]", "f"),
            (
                "select array[row(1,2),row(1,2)] = array[row(1,2),row(1,2::bigint)]",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select array[row(1,2)] is distinct from array[row(1,2::bigint)]",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select array[row(1,2)] @> array[row(1,2::bigint)]",
                "ERROR:  42804: cannot compare dissimilar column types bigint and integer at record column 2",
            ),
            (
                "select array[row(1,'x')] @> array[row(1,'x')]",
                "ERROR:  42883: could not identify an equality operator for type unknown",
            ),
            (
                "select row(1,2) = any(array[row(1,2::bigint)])",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
        ],
    );
}

#[test]
fn records_of_every_kind() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y'),(null,'z')", ""),
            ("create type pq as (a int, b text)", ""),
            ("create temp table tq (p pq, k bigint)", ""),
            ("insert into tq values (row(1,'x'),1),(row(2,null),2)", ""),
            ("select rr = row(1,'x'::text) from rr", "t\nf\nf"),
            (
                "select rr = row(1::bigint,'x'::text) from rr",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            ("select rr < row(2,'x'::text) from rr", "t\nf\nf"),
            (
                "select p = row(1,'x') from tq",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select p = row(1::bigint,'x') from tq",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 1",
            ),
            (
                "select p = row(1,'x',3) from tq",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            ("select p = p from tq", "t\nt"),
            ("select p < row(2,'zz')::pq from tq", "t\nf"),
            ("select p = row(2,null)::pq from tq", "f\nt"),
            ("select p <> row(2,null)::pq from tq", "t\nf"),
            ("select row(1,null) = row(1,null)", "NULL"),
            ("select row(1,null)::pq = row(1,null)::pq", "t"),
            ("select array[p] = array[row(1,'x')::pq] from tq", "t\nf"),
            ("select x = y from (select row(1,2) x, row(1,2) y) s", "t"),
            (
                "select x = y from (select row(1,2) x, row(1,2::bigint) y) s",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select x = y from (select row(1,2) x, row(1) y) s",
                "ERROR:  42804: cannot compare record types with different numbers of columns",
            ),
            ("select x = y from (select row(1,2) x, row(2) y) s", "f"),
            (
                "select x is distinct from y from (select row(1,2) x, row(1,2::bigint) y) s",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            (
                "select x, count(*) from (values (row(1,2)),(row(1,2))) v(x) group by x",
                "(1,2)|2",
            ),
            (
                "select max(x) from (values (row(1,2)),(row(1,3))) v(x)",
                "(1,3)",
            ),
            ("select row(1,2)::text = '(1,2)'", "t"),
            ("select case row(1,2) when row(1,2) then 'y' end", "y"),
            ("select nullif(row(1,2),row(1,2))", "NULL"),
            ("select greatest(row(1,2),row(1,3))", "(1,3)"),
        ],
    );
}

#[test]
fn whole_rows_and_their_arrays() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table rr (a int, b text)", ""),
            ("insert into rr values (1,'x'),(2,'y')", ""),
            (
                "select (select rr from rr where a = 2) from rr",
                "(2,y)\n(2,y)",
            ),
            ("select (select count(rr) from rr) from rr", "2\n2"),
            ("select (select max(rr.*) from rr) from rr", "(2,y)\n(2,y)"),
            (
                "select (select array_agg(rr) from rr) from rr",
                "{\"(1,x)\",\"(2,y)\"}\n{\"(1,x)\",\"(2,y)\"}",
            ),
            ("select array(select a from rr) from rr", "{1,2}\n{1,2}"),
            ("select array(select rr.b from rr) from rr", "{x,y}\n{x,y}"),
            (
                "select (select s from (select rr from rr) s limit 1) from rr",
                "(\"(1,x)\")\n(\"(1,x)\")",
            ),
            (
                "select (select array_agg(q) from (select rr as q from rr) s) from rr",
                "{\"(1,x)\",\"(2,y)\"}\n{\"(1,x)\",\"(2,y)\"}",
            ),
            (
                "select exists(select rr from rr where rr.a = 9) from rr",
                "f\nf",
            ),
            (
                "select (select r from rr r where r.a = rr.a) from rr",
                "(1,x)\n(2,y)",
            ),
        ],
    );
}

#[test]
fn in_a_where_and_under_any() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type pq as (a int, b text)", ""),
            ("create temp table tq (p pq, k int)", ""),
            ("insert into tq values (row(1,'x'),1)", ""),
            (
                "select count(*) from tq where p = row(1,'x')",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select count(*) from tq where p = row(k,'x')",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select count(*) from tq where row(k,'x') = p",
                "ERROR:  42804: cannot compare dissimilar column types unknown and text at record column 2",
            ),
            (
                "select k from tq where row(k,'x') = any(array[row(1,'x')])",
                "ERROR:  42883: could not identify an equality operator for type unknown",
            ),
            (
                "select row(k,'x') = any(array[row(1,'x'::text)]) from tq",
                "ERROR:  42804: cannot compare dissimilar column types unknown and text at record column 2",
            ),
            (
                "select k from tq where p = any(array[row(1,'x')])",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select k from tq where p = any(array[row(1,'x'::text)])",
                "1",
            ),
            (
                "select k from tq where k > 0 and p = row(k,'x')",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select k from tq where k > 0 and p < row(k,'x')",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
            (
                "select k, case when p = row(k,'x') then 1 end from tq",
                "ERROR:  42804: cannot compare dissimilar column types text and unknown at record column 2",
            ),
        ],
    );
}
