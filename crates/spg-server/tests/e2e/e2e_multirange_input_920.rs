//! 9.2.0 — text that is no multirange is refused with PostgreSQL 18.6's
//! DETAIL, and a range in it as that range is refused, under the literal.
//! SPG answered `malformed multirange literal` alone. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn multirange_input_refuses_with_postgresqls_detail() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let cases: &[(&str, &str)] = &[
        (
            "select '{'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '{[1,2)'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2)\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '[1,2)'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"[1,2)\"\nDETAIL:  Missing left brace.",
        ),
        (
            "select ''::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"\"\nDETAIL:  Missing left brace.",
        ),
        (
            "select '{[1,2),}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2),}\"\nDETAIL:  Expected range start.",
        ),
        (
            "select '{[1,2) [3,4)}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2) [3,4)}\"\nDETAIL:  Expected comma or end of multirange.",
        ),
        (
            "select '{[1,2)}x'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2)}x\"\nDETAIL:  Junk after closing right brace.",
        ),
        (
            "select '{x}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{x}\"\nDETAIL:  Expected range start.",
        ),
        (
            "select '{,[1,2)}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{,[1,2)}\"\nDETAIL:  Expected range start.",
        ),
        (
            "select '{[1,2),,[3,4)}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2),,[3,4)}\"\nDETAIL:  Expected range start.",
        ),
        (
            "select '{[1,2}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2}\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '{[1,a)}'::int4multirange",
            "ERROR:  22P02: invalid input syntax for type integer: \"a\"",
        ),
        (
            "select '{[2,1)}'::int4multirange",
            "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
        ),
        ("select '{empty}'::int4multirange", "{}"),
        ("select '{empty,[1,2)}'::int4multirange", "{[1,2)}"),
        (
            "select '{emptyx}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{emptyx}\"\nDETAIL:  Expected comma or end of multirange.",
        ),
        (
            "select ' { [1,2) , (3,5] } '::int4multirange",
            "{[1,2),[4,6)}",
        ),
        ("select '{ }'::int4multirange", "{}"),
        (
            "select '{[1,2)]'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2)]\"\nDETAIL:  Expected comma or end of multirange.",
        ),
        ("select '{(,)}'::int4multirange", "{(,)}"),
        (
            "select '{[1,2,3)}'::int4multirange",
            "ERROR:  22P02: malformed range literal: \"[1,2,3)\"\nDETAIL:  Too many commas.",
        ),
        (
            "select '{[1,2)'::nummultirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,2)\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '{[\"2020-01-01\",)'::datemultirange",
            "ERROR:  22P02: malformed multirange literal: \"{[\"2020-01-01\",)\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '{[1,}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{[1,}\"\nDETAIL:  Unexpected end of input.",
        ),
        (
            "select '{(1 2)}'::int4multirange",
            "ERROR:  22P02: malformed range literal: \"(1 2)\"\nDETAIL:  Missing comma after lower bound.",
        ),
        ("select '{EMPTY , (1,2)}'::nummultirange", "{(1,2)}"),
        (
            "select '{\"[1,2)\"}'::int4multirange",
            "ERROR:  22P02: malformed multirange literal: \"{\"[1,2)\"}\"\nDETAIL:  Expected range start.",
        ),
    ];
    for (sql, want) in cases {
        let Some(want) = want.strip_prefix("ERROR:  ") else {
            check(&mut s, &[(sql, want)]);
            continue;
        };
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let detail = field(&e.body, b'D').map(|d| format!("\nDETAIL:  {d}"));
        let got = format!(
            "{}: {}{}",
            field(&e.body, b'C').unwrap_or_default(),
            field(&e.body, b'M').unwrap_or_default(),
            detail.unwrap_or_default()
        );
        assert_eq!(got, *want, "{sql}");
    }
}

/// The caret sits under the multirange literal, a range in it refused too.
#[test]
fn a_refused_multirange_is_pointed_at() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "select '{[1,2)'::int4multirange",
        "select '{[1,a)}'::int4multirange",
        "select '{[2,1)}'::int4multirange",
        "select '{[1,2,3)}'::int4multirange",
        "select '{(1 2)}'::int4multirange",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'P').as_deref(), Some("8"), "{sql}");
    }
}

#[test]
fn a_range_of_a_users_subtype_orders_its_bounds() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type tr as range (subtype = text, collation = \"C\")",
                "",
            ),
            ("select '{[a,b),[c,d)}'::tr_multirange", "{[a,b),[c,d)}"),
            ("select '{[c,d),[a,b)}'::tr_multirange", "{[a,b),[c,d)}"),
            ("select '{[a,c),[b,d)}'::tr_multirange", "{[a,d)}"),
            (
                "select tr_multirange(tr('a','b'), tr('c','d'))",
                "{[a,b),[c,d)}",
            ),
            ("select '{[1,2),[3,4)}'::int4multirange", "{[1,2),[3,4)}"),
            ("create type fr as range (subtype = float8)", ""),
            (
                "select '{[1,2),[3,4)}'::fr_multirange, '{[3,4),[1,2.5)}'::fr_multirange",
                "{[1,2),[3,4)}|{[1,2.5),[3,4)}",
            ),
            (
                "select tr('a','c') @> 'b'::text, tr('a','c') @> 'd'::text, tr('a','c') && tr('b','e'), tr('a','c') && tr('c','e')",
                "t|f|t|f",
            ),
            (
                "select tr('a','c') << tr('d','e'), tr('a','c') -|- tr('c','e'), tr('a','c') * tr('b','e'), tr('a','c') + tr('b','e')",
                "t|t|[b,c)|[a,e)",
            ),
            (
                "select tr('a','c') - tr('b','e'), tr('a','c') = tr('a','c'), tr('a','c') < tr('a','d'), lower(tr('a','c'))",
                "[a,b)|t|t|a",
            ),
            (
                "select '{[a,c),[e,g)}'::tr_multirange @> 'f'::text, '{[a,c),[e,g)}'::tr_multirange - '{[b,f)}'::tr_multirange",
                "t|{[a,b),[f,g)}",
            ),
            (
                "select range_agg(r) from (values (tr('a','c')),(tr('b','d')),(tr('x','z'))) v(r)",
                "{[a,d),[x,z)}",
            ),
            (
                "select tr('c','a')",
                "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
            ),
            ("create type tir as range (subtype = time)", ""),
            (
                "select tir('10:00','12:00') @> '11:00'::time, tir('10:00','12:00') @> '13:00'::time, tir('10:00','12:00') && tir('11:00','13:00')",
                "t|f|t",
            ),
            (
                "select '{[10:00,11:00),[12:00,13:00)}'::tir_multirange",
                "{[10:00:00,11:00:00),[12:00:00,13:00:00)}",
            ),
            ("create type sr as range (subtype = int2)", ""),
            (
                "select sr(1::int2,5::int2) @> 3::int2, sr(1::int2,5::int2) @> 7::int2, '{[1,2),[3,4)}'::sr_multirange",
                "t|f|{[1,2),[3,4)}",
            ),
            ("create type ur as range (subtype = uuid)", ""),
            (
                "select ur('00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000005') @> '00000000-0000-0000-0000-000000000003'::uuid",
                "t",
            ),
        ],
    );
}

#[test]
fn a_quoted_bound_may_hold_a_bracket() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type tr as range (subtype = text, collation = \"C\")",
                "",
            ),
            (
                "select '{[\"a)\",b), [c,\"d]\\\\\\\"\"]}'::tr_multirange",
                "{[\"a)\",b),[c,\"d]\\\\\"\"\"]}",
            ),
            ("select '{[\"a)\",b)}'::tr_multirange", "{[\"a)\",b)}"),
        ],
    );
}
