//! 9.2.0 — `(e).*` anywhere but as a whole select item is refused as
//! PostgreSQL 18.6 refuses it (0A000, under the expression), while a row
//! constructor's `t.*` entry still stands; and a JSON aggregate writes an
//! `oid` as a string. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `(x).*` in an expression, a call's argument, a cast and WHERE, over a catalog.
#[test]
fn a_nested_row_expansion_is_refused() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select (x).* is not null from pg_am x limit 1",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select (x).* + 1 from pg_am x limit 1",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select 1 from pg_am x where (x).* is null",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select coalesce((x).*) from pg_am x",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select (x).*::text from pg_am x",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select f((x).*) from pg_am x",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
        ],
    );
}

/// The same over a table, IS NULL and an extra pair of parentheses included.
#[test]
fn a_nested_row_expansion_over_a_table_is_refused() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table t (a int)", ""),
            ("insert into t values (1)", ""),
            (
                "select (t).* is not null from t",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select 1 from t where (t).* is null",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
            (
                "select (t).* is not null from t x",
                "ERROR:  42703: column \"t\" does not exist",
            ),
            (
                "select ((t).*) is not null from t",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
        ],
    );
}

/// A row constructor's `t.*` entry is every column, IS NULL over it included.
#[test]
fn a_row_constructors_star_entry_stands() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table u (a int, b int)", ""),
            ("insert into u values (null, null), (1, 2)", ""),
            (
                "select row(u.*) is null, row(u.*, 1) from u order by 2",
                "f|(1,2,1)\nt|(,,1)",
            ),
            ("select count(*) from u where row(u.*) is not null", "1"),
        ],
    );
}

/// `json_agg`, `jsonb_agg` and `json_object_agg` write an `oid` as a string, as `to_json` does.
#[test]
fn a_json_aggregate_writes_an_oid_as_a_string() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select json_agg(oid) from (select oid from pg_am where amname in ('heap','btree') order by oid) s",
                "[\"2\", \"403\"]",
            ),
            (
                "select jsonb_agg(oid) from (select oid from pg_am where amname = 'heap') s",
                "[\"2\"]",
            ),
            (
                "select json_build_object('o', oid), to_json(oid), json_build_array(oid) from pg_am where amname = 'heap'",
                "{\"o\" : \"2\"}|\"2\"|[\"2\"]",
            ),
            (
                "select json_agg(x) from (select oid as x from pg_am where amname = 'heap') s",
                "[\"2\"]",
            ),
            (
                "select json_object_agg(amname, oid) from pg_am where amname = 'heap'",
                "{ \"heap\" : \"2\" }",
            ),
            (
                "select (x).* is not null from pg_am x limit 1",
                "ERROR:  0A000: row expansion via \"*\" is not supported here",
            ),
        ],
    );
}

/// The refusal sits under the expression inside the parentheses.
#[test]
fn a_nested_row_expansion_is_refused_under_its_expression() {
    use crate::e2e_error_position_900::{field, query};
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table t (a int)");
    for (sql, at) in [
        ("select (t).* is not null from t", "t).*"),
        ("select 1 from t where (t).* + 1 = 2", "t).*"),
        ("select coalesce(((t).*)) from t", "t).*"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let want = (sql.find(at).expect(at) + 1).to_string();
        assert_eq!(
            (field(&e.body, b'C'), field(&e.body, b'P')),
            (Some(String::from("0A000")), Some(want)),
            "{sql}"
        );
    }
}
