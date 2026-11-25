//! 9.2.0 — comparing records whose fields are of user types, and a subquery
//! named by TABLE or of another width. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn user_types_in_the_records_compared() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type mood as enum ('a','b')", ""),
            ("create domain di as int", ""),
            ("create type pq as (a int, m mood)", ""),
            ("create table tm (m mood, d di, p pq, k int)", ""),
            ("create table one (k int)", ""),
            ("insert into one values (1),(2)", ""),
            ("insert into tm values ('a', 1, row(1,'a'), 1)", ""),
            ("select array[row(m)] = array[row('a'::mood)] from tm", "t"),
            (
                "select array[row(m)] = array[row('a'::text)] from tm",
                "ERROR:  42804: cannot compare dissimilar column types mood and text at record column 1",
            ),
            (
                "select array[row(d)] = array[row(1)] from tm",
                "ERROR:  42804: cannot compare dissimilar column types di and integer at record column 1",
            ),
            ("select array[row(d)] = array[row(d)] from tm", "t"),
            (
                "select p = row(1,'a'::text) from tm",
                "ERROR:  42804: cannot compare dissimilar column types mood and text at record column 2",
            ),
            ("select p = row(1,'a'::mood) from tm", "t"),
            ("select p = row(k,m) from tm", "t"),
            (
                "select row(row(1,2)) = any(array[row(row(1,2::bigint))])",
                "ERROR:  42804: cannot compare dissimilar column types integer and bigint at record column 2",
            ),
            ("select row(row(1,2)) = any(array[row(row(1,2))])", "t"),
            ("select array[row(p)] = array[row(p)] from tm", "t"),
            (
                "select array[row(k)] = array[row(p)] from tm",
                "ERROR:  42804: cannot compare dissimilar column types integer and pq at record column 1",
            ),
            (
                "select array[row(1,2)] = '{\"(1,2)\"}'",
                "ERROR:  0A000: input of anonymous composite types is not implemented",
            ),
            ("select k in (table one) from tm", "t"),
            ("select 2 < any(table one), 1 < all(table one)", "f|f"),
            (
                "select (k,d) < any(select *, 1 from one o, one p) from tm",
                "ERROR:  42601: subquery has too many columns",
            ),
            (
                "select (k,d) < any(select * from one) from tm",
                "ERROR:  42601: subquery has too few columns",
            ),
            ("select (k,k) <> all(select k, k + 1 from one) from tm", "t"),
            ("select (k,k) <> all(select k, k from one) from tm", "f"),
            (
                "select (k,k) <> all(select k, null::int from one) from tm",
                "NULL",
            ),
            (
                "create table x1 as select array[row(1,2)] as x",
                "ERROR:  42P16: column \"x\" has pseudo-type record[]",
            ),
            (
                "create view x2 as select array_agg(row(1,2)) as x",
                "ERROR:  42P16: column \"x\" has pseudo-type record[]",
            ),
            (
                "create table x3 as select row(1,2) as x",
                "ERROR:  42P16: column \"x\" has pseudo-type record",
            ),
        ],
    );
}

/// `array_agg` of a relation's rows is an array of its row type.
#[test]
fn an_array_of_rows_is_told_by_the_row_types_array() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table rt (a int)", ""),
            ("insert into rt values (1)", ""),
        ],
    );
    let told =
        crate::e2e_array_type_oids_v7400::column_type_oids(&mut s, "select array_agg(rt) from rt");
    let want = format!("{}", told[0]);
    check(
        &mut s,
        &[(
            "select typarray from pg_type where typname = 'rt'",
            want.as_str(),
        )],
    );
}
