//! 9.2.0 — the text input every range type shares, built-in or declared:
//! text that is no range is refused with PostgreSQL 18.6's DETAIL, a bound
//! that is no value of the subtype under its literal, and a multirange
//! column is told its own type. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// Text that is no range is refused with PostgreSQL's DETAIL, every range type alike.
#[test]
fn range_input_refuses_with_postgresqls_detail() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select ' [1,2)'::numrange, '[1,2) '::numrange, ' empty '::numrange, 'EMPTY'::numrange, '[\"1\",\"2\")'::numrange",
                "[1,2)|[1,2)|empty|empty|[1,2)",
            ),
            (
                "select 'empty x'::numrange",
                "ERROR:  22P02: malformed range literal: \"empty x\"\nDETAIL:  Junk after \"empty\" key word.",
            ),
            (
                "select '[1)'::numrange",
                "ERROR:  22P02: malformed range literal: \"[1)\"\nDETAIL:  Missing comma after lower bound.",
            ),
            (
                "select '[1,2]]'::numrange",
                "ERROR:  22P02: malformed range literal: \"[1,2]]\"\nDETAIL:  Junk after right parenthesis or bracket.",
            ),
            (
                "select 'junk'::numrange",
                "ERROR:  22P02: malformed range literal: \"junk\"\nDETAIL:  Missing left parenthesis or bracket.",
            ),
            (
                "select '[1,2'::numrange",
                "ERROR:  22P02: malformed range literal: \"[1,2\"\nDETAIL:  Unexpected end of input.",
            ),
            (
                "select '[1,2,3)'::numrange",
                "ERROR:  22P02: malformed range literal: \"[1,2,3)\"\nDETAIL:  Too many commas.",
            ),
            (
                "select ''::numrange",
                "ERROR:  22P02: malformed range literal: \"\"\nDETAIL:  Missing left parenthesis or bracket.",
            ),
            (
                "select '[ 1 , 2 )'::int4range, '[,)'::int4range, '(,5]'::daterange",
                "ERROR:  22007: invalid input syntax for type date: \"5\"",
            ),
        ],
    );
}

/// A misordered or unreadable bound sits under its literal; `range_merge` reads a literal beside a range as one.
#[test]
fn range_input_errors_point_at_their_literal() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select '[3,1)'::numrange",
                "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
            ),
            (
                "select '[x,2)'::numrange",
                "ERROR:  22P02: invalid input syntax for type numeric: \"x\"",
            ),
            (
                "select 'junk'::numrange",
                "ERROR:  22P02: malformed range literal: \"junk\"\nDETAIL:  Missing left parenthesis or bracket.",
            ),
            ("select range_merge('[1,2)'::numrange, '[5,6)')", "[1,6)"),
        ],
    );
}

/// A multirange column is told its own type on the wire.
#[test]
fn a_multirange_is_told_its_own_type() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create temp table mrt (n nummultirange, i8 int8multirange)",
    );
    check(
        &mut s,
        &[(
            "select attname, atttypid, atttypid::regtype from pg_attribute where attrelid = 'mrt'::regclass and attnum > 0 order by attnum",
            "n|4532|nummultirange\ni8|4536|int8multirange",
        )],
    );
}
