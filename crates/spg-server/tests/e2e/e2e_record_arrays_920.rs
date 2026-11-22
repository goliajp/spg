//! `ARRAY[ROW(…)]` is a `record[]` whose elements stay records, as on
//! PostgreSQL 18.6 (SPG built a `text[]` of their text); a SQL function's
//! `pg_typeof($1)` names the user type its parameter is declared as (SPG
//! said `record`, the base type or `text`); and a `record[]` column is
//! refused as the pseudo-type it is. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_array_of_rows_is_a_record_array() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type pt as (a int, b text)",
        "create table tt (a int, b text)",
        "insert into tt values (1, 'x')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        // an array of a table's rows is that row type's array
        (
            "select pg_typeof(array[tt]), array[tt] from tt",
            vec!["tt[]|{\"(1,x)\"}"],
        ),
        (
            "select pg_typeof(array[row(1,'x')]), array[row(1,'x'), row(2,'y'), null]",
            vec!["record[]|{\"(1,x)\",\"(2,y)\",NULL}"],
        ),
        (
            "select (array[row(1,'x')])[1], pg_typeof((array[row(1,'x')])[1]), \
             array_length(array[row(1,'x'), row(2, 'y')], 1)",
            vec!["(1,x)|record|2"],
        ),
        (
            "select unnest(array[row(1,'x'), row(2,'y')])",
            vec!["(1,x)", "(2,y)"],
        ),
        (
            "select pg_typeof(array[row(1,'x')::pt]), array_to_json(array[row(1,'x')])",
            vec!["pt[]|[{\"f1\":1,\"f2\":\"x\"}]"],
        ),
        (
            "select array[row(1,'x')] < array[row(2,'x')], \
             array[row(1,'x'::text)] = array[row(1,'x'::text)]",
            vec!["t|t"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select array[row(1,'x')] = '{\"(1,x)\"}'",
            "input of anonymous composite types is not implemented",
        ),
        (
            "create table q (q record[])",
            "column \"q\" has pseudo-type record[]",
        ),
        (
            "create table q (q cstring[])",
            "column \"q\" has pseudo-type cstring",
        ),
        (
            "create table q (q anyelement[])",
            "type \"anyelement[]\" does not exist",
        ),
    ] {
        let (e, _) = err_detail(&mut s, sql);
        assert!(e.ends_with(want), "{sql}: {e}");
    }
}

#[test]
fn a_sql_function_reads_its_parameters_as_their_declared_user_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type pt as (a int, b text)",
        "create type en as enum ('x', 'y')",
        "create domain pd as int check (value > 0)",
        "create function f1(pt) returns text language sql as 'select pg_typeof($1)::text'",
        "create function f2(p pt) returns text language sql as 'select pg_typeof(p)::text'",
        "create function f4(pd) returns text language sql as 'select pg_typeof($1)::text'",
        "create function f5(en) returns text language sql as 'select pg_typeof($1)::text'",
        "create function g1(pt) returns text language sql as \
         'select pg_typeof($1)::text from (select 1) s'",
        "create function g2(e en) returns setof text language sql as \
         'select pg_typeof(e)::text from (select 1) s'",
        "create function g4(e en) returns boolean language sql as 'select e < ''y'''",
        "create function f3(pt) returns int language sql as 'select ($1).a'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select f1(row(1,'x')::pt), f2(row(1,'x')::pt), f4(3), f5('x'), \
             g1(row(1,'x')::pt), (select g2('x')), g4('x'), f3(row(1,'x')::pt)"
        ),
        ["pt|pt|pd|en|pt|en|t|1"]
    );
}

/// An element of an anonymous `record[]` has no field a query can name, and
/// its untyped strings stay `unknown`, which has no equality; an element of
/// an array of a table's rows is that row type. Two records compare only
/// where each column is of one type in both. Expected values are
/// PostgreSQL 18.6's, positions 1-based.
#[test]
fn an_anonymous_record_has_no_field_names_and_unknown_has_no_equality() {
    use crate::e2e_operator_refusal_920::simple;
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type pt as (a int, b text)",
        "create table tt (a int, b text)",
        "insert into tt values (1, 'x')",
    ] {
        ok(&mut s, sql);
    }
    let unnamed = |at: usize| Some((String::from("42703"), Some(at)));
    let no_eq = Some((String::from("42883"), None));
    let dissimilar = Some((String::from("42804"), None));
    for (sql, want) in [
        ("select ((array[row(1,'x')])[1]).f1", unnamed(10)),
        ("select ((array[row(1,'x'::text)])[1]).f2", unnamed(10)),
        ("select 1, (((array[row(1,'x')]))[1]).f1", unnamed(14)),
        (
            "select (x[1]).f1 from (select array[row(1,'x')] x) s",
            unnamed(9),
        ),
        ("select (row(1,'x')).f9", unnamed(9)),
        (
            "select array[row(1,'x')] = array[row(1,'x')]",
            no_eq.clone(),
        ),
        (
            "select array[row(1,'x')] <> array[row(1,'x')]",
            no_eq.clone(),
        ),
        (
            "select array[row(1,'x')] is distinct from array[row(1,'x')]",
            no_eq.clone(),
        ),
        // a NULL in a ROW is as untyped, and fields of two types do not compare
        (
            "select array[row(1, null)] = array[row(1, null)]",
            no_eq.clone(),
        ),
        ("select array[row(null)] = array[row('x')]", no_eq.clone()),
        (
            "select array[row(1,2)] = array[row(1,'2'::text)]",
            dissimilar.clone(),
        ),
        (
            "select array[row(1,'x')] = array[row(1,'x'::text)]",
            dissimilar.clone(),
        ),
        (
            "select array[row(1)] = array[row(1::bigint)]",
            dissimilar.clone(),
        ),
        (
            "select array[row(1, null)] = array[row(1, 'x'::text)]",
            dissimilar.clone(),
        ),
    ] {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select (row(1,'x')).f1, (x[1]).a from (select array[row(1,'x')::pt] x) s",
            "1|1",
        ),
        (
            "select array[row(1,'x'::text)] = array[row(1,'x'::text)]",
            "t",
        ),
        ("select row(1,'x') = row(1,'x')", "t"),
        (
            "select pg_typeof((array[tt])[1]), ((array[tt])[1]).b from tt",
            "tt|x",
        ),
        (
            "select pg_typeof(x) from (select array[row(1,'x')::pt] x) s",
            "pt[]",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), vec![want], "{sql}");
    }
}
