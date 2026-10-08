//! 9.2.0 — a call whose every argument is an untyped literal is resolved
//! as PostgreSQL 18.6 resolves it. Overloads that leave a position
//! undecided are `function f(unknown, …) is not unique` with its HINT and
//! the caret under the name (`age`, `date_part`, `date_trunc`, `to_char`,
//! and EXTRACT, which PostgreSQL reports as `pg_catalog.extract`); a
//! literal the overloads type as a timestamp is a timestamptz, so
//! `date_bin` over literals answers one.

use crate::common;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

const HINT: &str =
    "Could not choose a best candidate function. You might need to add explicit type casts.";

#[test]
fn an_all_literal_call_resolves_as_postgresql_resolves_it() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    for (sql, message, at) in [
        (
            "SELECT age('2024-01-01')",
            "function age(unknown) is not unique",
            "8",
        ),
        (
            "SELECT date_part('day', '2024-01-02')",
            "function date_part(unknown, unknown) is not unique",
            "8",
        ),
        (
            "SELECT date_trunc('day', '2024-01-01 10:00')",
            "function date_trunc(unknown, unknown) is not unique",
            "8",
        ),
        (
            "SELECT to_char('2024-01-02', 'YYYY')",
            "function to_char(unknown, unknown) is not unique",
            "8",
        ),
        (
            "SELECT extract(day from '2024-01-02')",
            "function pg_catalog.extract(unknown, unknown) is not unique",
            "8",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let get = |c| field(&e.body, c).unwrap_or_default();
        assert_eq!(
            (get(b'C'), get(b'M'), get(b'P'), get(b'H')),
            ("42725".into(), message.into(), at.into(), HINT.into()),
            "{sql}"
        );
    }
    let got = describe_and_run(
        &mut s,
        "SELECT date_bin('1 day', '2024-01-01 10:00', '2024-01-01')::text, \
         pg_typeof(date_bin('1 day', '2024-01-01 10:00', '2024-01-01'))::text",
        &[],
    );
    assert_eq!(got.rows, ["2024-01-01 00:00:00+00"]);
    // typed arguments still decide as before
    let got = describe_and_run(
        &mut s,
        "SELECT age('2024-01-02'::date, '2024-01-01')::text",
        &[],
    );
    assert_eq!(got.rows, ["1 day"]);
}
