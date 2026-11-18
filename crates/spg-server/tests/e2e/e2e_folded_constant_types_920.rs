//! A constant in a WHERE clause keeps its type when it is evaluated ahead
//! of the scan: `n = '1'::text` on an integer column is refused as
//! PostgreSQL 18.6 refuses `integer = text`, where SPG matched the row,
//! and a seek on a column of the constant's own type still uses its index.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, q, unique_dir};

#[test]
fn a_folded_constant_keeps_its_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table td (n int, s text, u uuid, b bytea, m numeric)",
        "insert into td values (1, '1', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', '\\x01', 7)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select n from td where n = '1'::text", "integer = text"),
        (
            "select n from td where n = ('1'::text || '')",
            "integer = text",
        ),
        (
            "select n from td where n in (1, 'x'::text)",
            "integer = text",
        ),
        (
            "select n from td where u = 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::text",
            "uuid = text",
        ),
        (
            "select n from td where s = 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid",
            "text = uuid",
        ),
        ("select n from td where b = '\\x01'::text", "bytea = text"),
    ] {
        let (e, _) = err_detail(&mut s, sql);
        assert_eq!(e, format!("42883 operator does not exist: {want}"), "{sql}");
    }
    for (sql, want) in [
        ("select n from td where s = 1::text", "1"),
        ("select n from td where m = 1.5 + 5.5", "1"),
        ("select n from td where n = 1.5 + 5.5", ""),
        ("select n from td where s like 1::text || '%'", "1"),
    ] {
        let got = q(&mut s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!(got.join(","), want, "{sql}");
    }
}

#[test]
fn a_folded_constant_of_the_column_type_still_seeks() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table cf (id int primary key, b bytea, s text, v varchar(5))",
        "insert into cf select g, decode(lpad(to_hex(g), 2, '0'), 'hex'), 'x' || g, 'y' || g \
         from generate_series(1, 50) g",
        "create index cf_b on cf (b)",
        "create index cf_s on cf (s)",
        "create index cf_v on cf (v)",
        "create index cf_l on cf (lower(s))",
    ] {
        ok(&mut s, sql);
    }
    for (sql, index, cond) in [
        ("b = '\\x07'::bytea", "cf_b", "(b = '\\x07'::bytea)"),
        ("b = '\\x07'", "cf_b", "(b = '\\x07'::bytea)"),
        ("s = 'x' || '7'", "cf_s", "(s = 'x7'::text)"),
        ("v = 'y7'::text", "cf_v", "((v)::text = 'y7'::text)"),
        ("lower(s) = 'x7'::text", "cf_l", "(lower(s) = 'x7'::text)"),
    ] {
        let plan = ok(
            &mut s,
            &format!("explain (costs off) select id from cf where {sql}"),
        );
        assert_eq!(
            plan,
            [
                format!("Index Scan using {index} on cf"),
                format!("  Index Cond: {cond}")
            ],
            "{sql}"
        );
        assert_eq!(
            ok(&mut s, &format!("select id from cf where {sql}")),
            ["7"],
            "{sql}"
        );
    }
    // an IN list names the index on its column, not the primary key
    for (list, index, cond) in [
        (
            "s in ('x7'::text, 'x8')",
            "cf_s",
            "(s = ANY ('{x7,x8}'::text[]))",
        ),
        (
            "v in ('y7', 'y8')",
            "cf_v",
            "((v)::text = ANY ('{y7,y8}'::text[]))",
        ),
    ] {
        let plan = ok(
            &mut s,
            &format!("explain (costs off) select id from cf where {list}"),
        );
        assert_eq!(
            plan,
            [
                format!("Index Scan using {index} on cf"),
                format!("  Index Cond: {cond}")
            ],
            "{list}"
        );
    }
}
