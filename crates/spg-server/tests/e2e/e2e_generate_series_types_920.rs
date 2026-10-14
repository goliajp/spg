//! 9.2.0 — a `generate_series` column is described with the type the series
//! has, as on PostgreSQL 18.6: integer for integer bounds, bigint, numeric,
//! timestamp, and timestamptz for timestamptz or date bounds. SPG described
//! every one as bigint in a Describe while sending values of the right
//! type, so a client that decodes by the described type read an integer
//! column as bigint.

use crate::common;
use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_error_position_900::refused;
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

#[test]
fn a_series_is_described_by_its_bounds() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    // int4, int8, numeric, timestamp, timestamptz
    for (sql, oid) in [
        ("SELECT g FROM generate_series(1, 2) g", 23),
        ("SELECT generate_series(1, 2)", 23),
        ("SELECT g FROM generate_series(1, 2::bigint) g", 20),
        ("SELECT g FROM generate_series(1.5, 2.5) g", 1700),
        (
            "SELECT g FROM generate_series('2020-01-01'::timestamp, '2020-01-02', '1 hour') g",
            1114,
        ),
        (
            "SELECT g FROM generate_series(now(), now() + interval '1 day', '1 hour') g",
            1184,
        ),
        (
            "SELECT g FROM generate_series('2020-01-01'::date, '2020-01-02'::date, '1 day') g",
            1184,
        ),
    ] {
        let cols = row_description(&mut s, sql);
        assert_eq!(cols.first().map(|c| c.1), Some(oid), "{sql}");
        // the extended protocol describes the portal before it runs
        assert_eq!(
            describe_and_run(&mut s, sql, &[]).oids.first(),
            Some(&oid),
            "{sql}"
        );
    }
    // all-smallint bounds fit the integer and bigint series equally
    for sql in [
        "SELECT g FROM generate_series(1::smallint, 2::smallint) g",
        "SELECT g FROM generate_series(NULL::smallint, 2::smallint) g",
    ] {
        let (code, message, _) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (
                "42725",
                "function generate_series(smallint, smallint) is not unique"
            ),
            "{sql}"
        );
    }
    let cols = row_description(
        &mut s,
        "SELECT g, o FROM generate_series(1, 2) WITH ORDINALITY AS t(g, o)",
    );
    assert_eq!(cols.iter().map(|c| c.1).collect::<Vec<_>>(), [23, 20]);
    let got = describe_and_run(
        &mut s,
        "SELECT g, o FROM generate_series(1, 2) WITH ORDINALITY AS t(g, o)",
        &[],
    );
    assert_eq!(got.oids, [23, 20]);
}
