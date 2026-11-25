//! 9.2.0 — a range type a user declares in the catalog, as PostgreSQL 18.6
//! lists it: `pg_type`, `pg_range`, `pg_attribute` and `information_schema`;
//! how DROP TYPE follows its uses and a rename its columns, and the
//! definitions and values surviving a restart. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `pg_type` lists the range type, its multirange and both arrays; `pg_range` the range type.
#[test]
fn the_catalog_lists_a_range_type() {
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
                "create type tr as range (subtype = text, collation = \"C\", multirange_type_name = trs)",
                "",
            ),
            (
                "select typname, typtype, typcategory, typlen, typbyval, typalign, typstorage, typinput, typoutput, typreceive, typsend, typanalyze, typsubscript, typelem <> 0, typarray <> 0, typcollation, typnamespace::regnamespace from pg_type where typname in ('floatrange', '_floatrange', 'floatmultirange', '_floatmultirange', 'tr', '_tr', 'trs', '_trs') order by 1",
                "_floatmultirange|b|A|-1|f|d|x|array_in|array_out|array_recv|array_send|array_typanalyze|array_subscript_handler|t|f|0|public\n_floatrange|b|A|-1|f|d|x|array_in|array_out|array_recv|array_send|array_typanalyze|array_subscript_handler|t|f|0|public\n_tr|b|A|-1|f|i|x|array_in|array_out|array_recv|array_send|array_typanalyze|array_subscript_handler|t|f|0|public\n_trs|b|A|-1|f|i|x|array_in|array_out|array_recv|array_send|array_typanalyze|array_subscript_handler|t|f|0|public\nfloatmultirange|m|R|-1|f|d|x|multirange_in|multirange_out|multirange_recv|multirange_send|multirange_typanalyze|-|f|t|0|public\nfloatrange|r|R|-1|f|d|x|range_in|range_out|range_recv|range_send|range_typanalyze|-|f|t|0|public\ntr|r|R|-1|f|i|x|range_in|range_out|range_recv|range_send|range_typanalyze|-|f|t|0|public\ntrs|m|R|-1|f|i|x|multirange_in|multirange_out|multirange_recv|multirange_send|multirange_typanalyze|-|f|t|0|public",
            ),
            (
                "select rngtypid::regtype, rngsubtype::regtype, rngmultitypid::regtype, rngcollation, rngsubopc::regclass, rngcanonical, rngsubdiff from pg_range where rngtypid::regtype::text in ('floatrange', 'tr') order by 1",
                "floatrange|double precision|floatmultirange|0|3123|-|float8mi\ntr|text|trs|950|3126|-|-",
            ),
            (
                "select 'floatrange'::regtype, 'floatmultirange'::regtype, format_type('floatrange'::regtype, null), format_type('trs'::regtype, null), 'floatrange[]'::regtype",
                "floatrange|floatmultirange|floatrange|trs|floatrange[]",
            ),
            (
                "select t.typname, a.typname from pg_type t join pg_type a on a.oid = t.typarray where t.typname in ('floatrange', 'floatmultirange') order by 1",
                "floatmultirange|_floatmultirange\nfloatrange|_floatrange",
            ),
            (
                "select r.typname, e.typname from pg_type r join pg_type e on e.oid = r.typelem where r.typname in ('_floatrange', '_floatmultirange') order by 1",
                "_floatmultirange|floatmultirange\n_floatrange|floatrange",
            ),
        ],
    );
}

/// `DROP TYPE` refuses while a column uses the range or its multirange, and the multirange alone.
#[test]
fn dropping_a_range_type_follows_its_uses() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
                "",
            ),
            ("create table rt (r floatrange, m floatmultirange)", ""),
            (
                "drop type floatrange",
                "ERROR:  2BP01: cannot drop type floatrange because other objects depend on it\nDETAIL:  column m of table rt depends on type floatmultirange",
            ),
            (
                "drop type floatmultirange",
                "ERROR:  2BP01: cannot drop type floatmultirange because type floatrange requires it",
            ),
            ("drop table rt", ""),
            (
                "drop type floatmultirange",
                "ERROR:  2BP01: cannot drop type floatmultirange because type floatrange requires it",
            ),
            ("drop type floatrange", ""),
            (
                "select count(*) from pg_type where typname like '%floatr%' or typname like '%floatm%'",
                "0",
            ),
            ("create type floatrange as range (subtype = float8)", ""),
            ("create table rt2 (r floatrange)", ""),
            ("drop type floatrange cascade", ""),
            (
                "select attname from pg_attribute where attrelid = 'rt2'::regclass and attnum > 0",
                "........pg.dropped.1........",
            ),
            ("select count(*) from pg_range where rngtypid > 16000", "0"),
        ],
    );
}

/// A column of the type is the type in `pg_attribute`, and COPY writes its text form.
#[test]
fn a_range_column_is_its_type_in_the_catalog() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
                "",
            ),
            ("create table rt (r floatrange, m floatmultirange)", ""),
            ("insert into rt values ('[1,2]', '{[1,2)}')", ""),
            (
                "select attname, atttypid::regtype, attstorage, attalign from pg_attribute where attrelid = 'rt'::regclass and attnum > 0 order by attnum",
                "r|floatrange|x|d\nm|floatmultirange|x|d",
            ),
        ],
    );
}

/// A range type takes a comment and a new name, which its columns follow,
/// and its columns are USER-DEFINED in `information_schema`.
#[test]
fn a_range_type_is_renamed_and_described() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type floatrange as range (subtype = float8)", ""),
            ("create table rt (r floatrange)", ""),
            ("insert into rt values ('[1,2)')", ""),
            ("comment on type floatrange is 'a float range'", ""),
            (
                "select obj_description('floatrange'::regtype, 'pg_type')",
                "a float range",
            ),
            ("alter type floatrange rename to fr2", ""),
            ("select pg_typeof(r), r from rt", "fr2|[1,2)"),
            (
                "select typname from pg_type where typname in ('fr2', 'floatrange', 'floatmultirange', '_fr2') order by 1",
                "_fr2\nfloatmultirange\nfr2",
            ),
            ("select '[3,4)'::fr2", "[3,4)"),
            (
                "select data_type, udt_name from information_schema.columns where table_name = 'rt'",
                "USER-DEFINED|fr2",
            ),
            (
                "select user_defined_type_name from information_schema.user_defined_types where user_defined_type_name like 'f%'",
                "",
            ),
        ],
    );
}

/// The definitions, the columns using them and their values survive a restart.
#[test]
fn a_range_type_survives_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create type floatrange as range (subtype = float8, subtype_diff = float8mi)",
        "create type tr as range (subtype = text, collation = \"C\", multirange_type_name = trs)",
        "create table rt (r floatrange, m floatmultirange, t tr, u trs)",
        "insert into rt values ('[1,2]', '{[1,2),[5,6)}', '[\"a b\",c)', '{[a,b)}')",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select r, m, t, u, pg_typeof(r), pg_typeof(u) from rt",
                "[1,2]|{[1,2),[5,6)}|[\"a b\",c)|{[a,b)}|floatrange|trs",
            ),
            (
                "select rngtypid::regtype, rngsubtype::regtype, rngmultitypid::regtype, rngcollation, rngsubdiff from pg_range where rngtypid > 16384 order by 1",
                "floatrange|double precision|floatmultirange|0|float8mi\ntr|text|trs|950|-",
            ),
            (
                "insert into rt (r) values ('[3,1)')",
                "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
            ),
        ],
    );
}
