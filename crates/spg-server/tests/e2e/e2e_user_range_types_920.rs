//! 9.2.0 — range types a user declares (`CREATE TYPE r AS RANGE`), each
//! with its multirange, as PostgreSQL 18.6 makes, reads, names, lists and
//! drops them; and the range text input every range type shares, which
//! refuses what is no range with PostgreSQL's DETAIL. Expected values are
//! PostgreSQL 18.6's.

use std::fmt::Write as _;

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_pg_extended::{
    read_until_ready, send_bind_binary_results, send_execute, send_parse, send_sync,
};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `CREATE TYPE … AS RANGE`: each option checked, and the refusals worded, as PostgreSQL's.
#[test]
fn creating_a_range_type_checks_its_options() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type x1 as range (subtype = float8, foo = 1)",
                "ERROR:  42601: type attribute \"foo\" not recognized",
            ),
            (
                "create type x2 as range (subtype_diff = float8mi)",
                "ERROR:  42601: type attribute \"subtype\" is required",
            ),
            (
                "create type x3 as range (subtype = float8, subtype = int4)",
                "ERROR:  42601: conflicting or redundant options",
            ),
            (
                "create type x4 as range (subtype = nosuch)",
                "ERROR:  42704: type \"nosuch\" does not exist",
            ),
            (
                "create type x5 as range (subtype = float8, subtype_diff = nosuch)",
                "ERROR:  42883: function nosuch(double precision, double precision) does not exist",
            ),
            (
                "create type x6 as range (subtype = int4, collation = \"C\")",
                "ERROR:  42809: range collation specified but subtype does not support collation",
            ),
            (
                "create type x7 as range (subtype = float8, canonical = int4range_canonical)",
                "ERROR:  42P17: cannot specify a canonical function without a pre-created shell type",
            ),
            (
                "create type x9 as range (SUBTYPE = float8, Multirange_Type_Name = x9m)",
                "",
            ),
            (
                "create type x11 as range (subtype = float8, subtype_opclass = float8_ops)",
                "",
            ),
            (
                "create type x12 as range (subtype = float8, subtype_opclass = text_ops)",
                "ERROR:  42804: operator class \"text_ops\" does not accept data type double precision",
            ),
            (
                "create type x13 as range (subtype = float8, subtype_opclass = nosuch_ops)",
                "ERROR:  42704: operator class \"nosuch_ops\" does not exist for access method \"btree\"",
            ),
            (
                "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
                "",
            ),
            (
                "create type floatrange as range (subtype = float8)",
                "ERROR:  42710: type \"floatrange\" already exists",
            ),
            (
                "create type x14 as range (subtype = float8, multirange_type_name = floatmultirange)",
                "ERROR:  42710: type \"floatmultirange\" already exists",
            ),
            (
                "create type tr as range (subtype = text, collation = \"C\")",
                "",
            ),
        ],
    );
}

/// A range type's values: stored, read back, cast to and named by `pg_typeof`.
#[test]
fn a_range_types_values_read_and_are_named() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
                "",
            ),
            (
                "create type tr as range (subtype = text, collation = \"C\")",
                "",
            ),
            (
                "create table rt (r floatrange, m floatmultirange, t tr)",
                "",
            ),
            (
                "insert into rt values ('[1,2]', '{[1,2),[1.5,3)}', '[\"a,b\",\"c\\\"d\")')",
                "",
            ),
            ("insert into rt values ('(1.5,)', '{}', '[ a , b )')", ""),
            (
                "select * from rt",
                "[1,2]|{[1,3)}|[\"a,b\",\"c\"\"d\")\n(1.5,)|{}|[\" a \",\" b \")",
            ),
            (
                "select lower(r), upper(r), isempty(r), r && '[1.5,5)'::floatrange from rt",
                "1|2|f|t\n1.5|NULL|f|t",
            ),
            (
                "select '[1.5,2.5)'::floatrange, pg_typeof('[1.5,2.5)'::floatrange)",
                "[1.5,2.5)|floatrange",
            ),
            (
                "select r, pg_typeof(r), pg_typeof(m), pg_typeof(lower(r)) from rt",
                "[1,2]|floatrange|floatmultirange|double precision\n(1.5,)|floatrange|floatmultirange|double precision",
            ),
        ],
    );
}

/// Its constructors, operators, functions and aggregates, and what each result is named.
#[test]
fn a_range_types_functions_and_operators() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
                "",
            ),
            (
                "create table rt (id int, r floatrange, m floatmultirange)",
                "",
            ),
            (
                "insert into rt values (1, '[1,2]', '{[1,2)}'), (2, '[0.5,3)', '{[5,6)}'), (3, 'empty', '{}'), (4, '(,1)', '{(,0),[2,)}')",
                "",
            ),
            (
                "select floatrange(1, 2), floatrange(1, 2, '[]'), floatrange(null, 2), pg_typeof(floatrange(1, 2))",
                "[1,2)|[1,2]|(,2)|floatrange",
            ),
            (
                "select floatmultirange('[1,2)', '[5,6)'), floatmultirange(), pg_typeof(floatmultirange())",
                "{[1,2),[5,6)}|{}|floatmultirange",
            ),
            (
                "select r * '[1.5,5)'::floatrange, r + '[2,4)'::floatrange, pg_typeof(r * r) from rt where id = 1",
                "[1.5,2]|[1,4)|floatrange",
            ),
            (
                "select r - '[1.5,5)'::floatrange from rt where id = 1",
                "[1,1.5)",
            ),
            (
                "select id, r = '[1,2]'::floatrange, r < '[1,3)'::floatrange, r @> 1.5::float8, r <@ '[0,10)'::floatrange, r -|- '[2,3)'::floatrange from rt order by id",
                "1|t|t|t|t|f\n2|f|t|t|t|f\n3|f|t|f|t|f\n4|f|t|f|f|f",
            ),
            (
                "select range_agg(r), pg_typeof(range_agg(r)) from rt",
                "{(,3)}|floatmultirange",
            ),
            (
                "select range_merge(r, '[5,6)'), pg_typeof(range_merge(r, '[5,6)')) from rt where id = 1",
                "[1,6)|floatrange",
            ),
            (
                "select id, r from rt order by r, id",
                "3|empty\n4|(,1)\n2|[0.5,3)\n1|[1,2]",
            ),
            (
                "select distinct r from rt order by r",
                "empty\n(,1)\n[0.5,3)\n[1,2]",
            ),
            (
                "select m, m @> 5.5::float8, pg_typeof(m) from rt order by id",
                "{[1,2)}|f|floatmultirange\n{[5,6)}|t|floatmultirange\n{}|f|floatmultirange\n{(,0),[2,)}|t|floatmultirange",
            ),
            (
                "select lower_inc(r), upper_inc(r), lower_inf(r), upper_inf(r) from rt order by id",
                "t|t|f|f\nt|f|f|f\nf|f|f|f\nf|f|t|f",
            ),
            (
                "select r::text, '[1,2)'::text::floatrange, cast('[3,4]' as floatrange) from rt where id = 1",
                "[1,2]|[1,2)|[3,4]",
            ),
            (
                "select '[3,1)'::floatrange",
                "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
            ),
            (
                "select '[x,2)'::floatrange",
                "ERROR:  22P02: invalid input syntax for type double precision: \"x\"",
            ),
            (
                "select 'junk'::floatrange",
                "ERROR:  22P02: malformed range literal: \"junk\"\nDETAIL:  Missing left parenthesis or bracket.",
            ),
        ],
    );
}

/// A client is told each column's own type, and the binary format is
/// PostgreSQL's `range_send` and `multirange_send`.
#[test]
fn a_range_type_on_the_wire() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type floatrange as range (subtype = float8)");
    let oids = |s: &mut std::net::TcpStream, sql: &str| {
        crate::e2e_array_type_oids_v7400::column_type_oids(s, sql)
    };
    let typed = ok(
        &mut s,
        "select 'floatrange'::regtype::oid, 'floatmultirange'::regtype::oid",
    );
    let shown: Vec<u32> = oids(
        &mut s,
        "select '[1.5,2.5)'::floatrange, '{[1,2),[3,)}'::floatmultirange",
    );
    assert_eq!([format!("{}|{}", shown[0], shown[1])], typed.as_slice());
    // the built-in multiranges by their own oids, not anymultirange's
    assert_eq!(
        oids(
            &mut s,
            "select '{[1,2)}'::nummultirange, '{[1,2)}'::int8multirange"
        ),
        [4532, 4536]
    );
    send_parse(
        &mut s,
        "",
        "select '[1.5,2.5)'::floatrange, '{[1,2),[3,)}'::floatmultirange, 'empty'::floatrange, \
         '[1.5,2.5)'::numrange, '[1,3)'::int4range, '[2020-01-01,)'::daterange, \
         '(,\"2020-01-01 00:00:00+00\"]'::tstzrange, '{[1,2),[5,7)}'::int8multirange",
    );
    send_bind_binary_results(&mut s, "", "");
    send_execute(&mut s, "");
    send_sync(&mut s);
    let msgs = read_until_ready(&mut s);
    let row = &msgs.iter().find(|m| m.ty == b'D').expect("a row").body;
    let mut cells = Vec::new();
    let mut at = 2;
    for _ in 0..u16::from_be_bytes([row[0], row[1]]) {
        let len = i32::from_be_bytes(row[at..at + 4].try_into().unwrap()) as usize;
        let hex = row[at + 4..at + 4 + len]
            .iter()
            .fold(String::new(), |mut h, b| {
                let _ = write!(h, "{b:02x}");
                h
            });
        cells.push(hex);
        at += 4 + len;
    }
    assert_eq!(
        cells,
        [
            "02000000083ff8000000000000000000084004000000000000",
            "000000020000001902000000083ff00000000000000000000840000000000000000000000d12000000084008000000000000",
            "01",
            "020000000c0002000000000001000113880000000c000200000000000100021388",
            "0200000004000000010000000400000003",
            "120000000400001c89",
            "0c0000000800023e0786c26000",
            "0000000200000019020000000800000000000000010000000800000000000000020000001902000000080000000000000005000000080000000000000007",
        ]
    );
}

/// A range over timestamptz writes each bound with its offset, as one over
/// the built-in `tstzrange` does.
#[test]
fn a_timestamptz_range_writes_its_offset() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type tzr as range (subtype = timestamptz)", ""),
            (
                "select '[2020-01-01 00:00+00,2020-01-02 00:00+00)'::tzr, tzr('2020-01-01 00:00+00', null)",
                "[\"2020-01-01 00:00:00+00\",\"2020-01-02 00:00:00+00\")|[\"2020-01-01 00:00:00+00\",)",
            ),
        ],
    );
}

/// Each refusal's DETAIL, HINT and position, as PostgreSQL gives them: text
/// that is no range says why, a range literal's error sits under it, and a
/// drop lists every column using the range type or its multirange.
#[test]
fn refusals_carry_postgresqls_detail_hint_and_position() {
    use crate::e2e_error_position_900::{field, query};
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type floatrange as range (subtype = float8)",
        "create table rt (r floatrange, m floatmultirange)",
    ] {
        ok(&mut s, sql);
    }
    let at = |sql: &str, text: &str| Some((sql.find(text).expect(text) + 1).to_string());
    let malformed = "Junk after right parenthesis or bracket.";
    let cases: [(&str, &str, Option<&str>, Option<&str>, Option<&str>); 11] = [
        (
            "select '[1,2,3)'::numrange",
            "malformed range literal: \"[1,2,3)\"",
            Some("Too many commas."),
            None,
            Some("'[1,2,3)'"),
        ),
        (
            "select 'empty x'::numrange",
            "malformed range literal: \"empty x\"",
            Some("Junk after \"empty\" key word."),
            None,
            Some("'empty x'"),
        ),
        (
            "select '[1)'::numrange",
            "malformed range literal: \"[1)\"",
            Some("Missing comma after lower bound."),
            None,
            Some("'[1)'"),
        ),
        (
            "select '[1,2]]'::numrange",
            "malformed range literal: \"[1,2]]\"",
            Some(malformed),
            None,
            Some("'[1,2]]'"),
        ),
        (
            "select 'junk'::numrange",
            "malformed range literal: \"junk\"",
            Some("Missing left parenthesis or bracket."),
            None,
            Some("'junk'"),
        ),
        (
            "select '[1,2'::numrange",
            "malformed range literal: \"[1,2\"",
            Some("Unexpected end of input."),
            None,
            Some("'[1,2'"),
        ),
        (
            "select 1, '[3,1)'::numrange",
            "range lower bound must be less than or equal to range upper bound",
            None,
            None,
            Some("'[3,1)'"),
        ),
        (
            "select 1, '(,5]'::daterange",
            "invalid input syntax for type date: \"5\"",
            None,
            None,
            Some("'(,5]'"),
        ),
        (
            "drop type floatrange",
            "cannot drop type floatrange because other objects depend on it",
            Some(
                "column m of table rt depends on type floatmultirange\ncolumn r of table rt depends on type floatrange",
            ),
            Some("Use DROP ... CASCADE to drop the dependent objects too."),
            None,
        ),
        (
            "drop type floatmultirange",
            "cannot drop type floatmultirange because type floatrange requires it",
            None,
            Some("You can drop type floatrange instead."),
            None,
        ),
        (
            "create type x7 as range (subtype = float8, canonical = int4range_canonical)",
            "cannot specify a canonical function without a pre-created shell type",
            None,
            Some(
                "Create the type as a shell type, then create its canonicalization function, then do a full CREATE TYPE.",
            ),
            None,
        ),
    ];
    for (sql, message, detail, hint, literal) in cases {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let got = (
            field(&e.body, b'M'),
            field(&e.body, b'D'),
            field(&e.body, b'H'),
            field(&e.body, b'P'),
        );
        let want = (
            Some(message.to_string()),
            detail.map(String::from),
            hint.map(String::from),
            literal.and_then(|l| at(sql, l)),
        );
        assert_eq!(got, want, "{sql}");
    }
}
