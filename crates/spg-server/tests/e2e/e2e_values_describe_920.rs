//! 9.2.0 — a Describe of a `(VALUES …) v(a, b)` derived table types its
//! columns as PostgreSQL 18.6 does: by the names in the alias list, and
//! across every row, a NULL taking the other rows' type and numbers the
//! widest. SPG did not apply the alias list there, so every such column
//! was described as text, and an aggregate over one as text[].

use crate::common;
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

#[test]
fn a_values_column_is_described_by_its_rows() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    for (sql, oids) in [
        ("SELECT a FROM (VALUES (ARRAY[1,2])) v(a)", &[1007][..]),
        (
            "SELECT array_agg(a) FROM (VALUES (ARRAY[1,2]), (ARRAY[3,4])) v(a)",
            &[1007],
        ),
        (
            "SELECT a, b FROM (VALUES (1, 2.5), (2, NULL)) v(a, b)",
            &[23, 1700],
        ),
        ("SELECT a FROM (VALUES (NULL), (ARRAY[1.5])) v(a)", &[1231]),
        ("SELECT a FROM (VALUES (now()), (NULL)) v(a)", &[1184]),
        (
            "SELECT a FROM (VALUES (ARRAY['x']), (ARRAY['y'])) v(a)",
            &[1009],
        ),
        ("SELECT a FROM (VALUES (1), (2.5)) v(a)", &[1700]),
    ] {
        assert_eq!(describe_and_run(&mut s, sql, &[]).oids, oids, "{sql}");
    }
}
