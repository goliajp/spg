//! 9.2.0 — PostgreSQL's builtin collation provider (`ucs_basic`,
//! `pg_c_utf8`, `pg_unicode_fast`, and what `CREATE COLLATION ...
//! (provider = builtin)` makes) orders by code point, as `C` does. They
//! were ordered as the `en_US` locale: `a|B|é|_x|z` where PostgreSQL 18.6
//! answers `B|_x|a|z|é`. Case mapping stays per collation: full mapping
//! under `pg_unicode_fast`, simple under `pg_c_utf8`. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

const VALUES: &str = "('a'),('B'),('_x'),('é'),('z'),('Z'),('1'),(' a'),('ß'),('ǅ'),('Σ')";
const CODE_POINT: &str = " a|1|B|Z|_x|a|z|ß|é|ǅ|Σ";

#[test]
fn builtin_collations_order_by_code_point() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut s = connect(&addr);
    let agg = |c: &str| {
        format!("select string_agg(s, '|' order by s collate {c}) from (values {VALUES}) t(s)")
    };
    for c in ["ucs_basic", "pg_c_utf8", "pg_unicode_fast", "\"C\""] {
        assert_eq!(one(&mut s, &agg(c)), CODE_POINT, "{c}");
    }
    for (sql, want) in [
        (
            "select string_agg(s, '|' order by s collate unicode) \
             from (values ('a'),('B'),('_x'),('é'),('z')) t(s)",
            "_x|a|B|é|z",
        ),
        (
            "select 'a' < 'B' collate ucs_basic, 'a' < 'B' collate pg_c_utf8, \
             'a' < 'B' collate pg_unicode_fast, '_x' < 'a' collate pg_unicode_fast, \
             'é' > 'z' collate pg_c_utf8",
            "f|f|f|t|t",
        ),
        (
            "select min(s collate ucs_basic), max(s collate pg_c_utf8), \
             min(s collate pg_unicode_fast) from (values ('a'),('B'),('_x'),('é'),('z')) t(s)",
            "B|é|B",
        ),
        (
            "select upper('ß' collate pg_unicode_fast), upper('ß' collate pg_c_utf8), \
             lower('ΣΑΣ' collate pg_unicode_fast), lower('ΣΑΣ' collate pg_c_utf8), \
             initcap('ǆa' collate pg_unicode_fast), initcap('ǆa' collate pg_c_utf8)",
            "SS|ß|σας|σασ|ǅa|Ǆa",
        ),
        (
            "select collname, collprovider, collisdeterministic, collencoding, colllocale \
             from pg_collation where collname in ('ucs_basic','pg_c_utf8','pg_unicode_fast') \
             order by oid",
            "pg_c_utf8|b|t|6|C.UTF-8,ucs_basic|b|t|6|C,pg_unicode_fast|b|t|6|PG_UNICODE_FAST",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn builtin_collated_columns_indexes_and_created_collations() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "create table bt (s text collate pg_c_utf8)");
    ok(
        &mut s,
        "insert into bt values ('a'),('B'),('_x'),('é'),('z'),('Z'),('1'),(' a')",
    );
    ok(&mut s, "create index bt_i on bt (s)");
    ok(&mut s, "set enable_seqscan = off");
    ok(
        &mut s,
        "create table bu (s text collate ucs_basic primary key)",
    );
    ok(
        &mut s,
        "insert into bu values ('a'),('B'),('_x'),('é'),('z')",
    );
    ok(&mut s, "create table bf (s text)");
    ok(
        &mut s,
        "insert into bf values ('a'),('B'),('_x'),('é'),('z')",
    );
    ok(
        &mut s,
        "create index bf_i on bf (s collate pg_unicode_fast)",
    );
    ok(
        &mut s,
        "create collation mybu (provider = builtin, locale = 'C.UTF-8')",
    );
    ok(
        &mut s,
        "create collation mybf (provider = builtin, locale = 'PG_UNICODE_FAST')",
    );
    for (sql, want) in [
        (
            "select string_agg(s, '|' order by s) from bt",
            " a|1|B|Z|_x|a|z|é",
        ),
        (
            "select string_agg(s, '|') from (select s from bt where s > 'Z' order by s) q",
            "_x|a|z|é",
        ),
        (
            "select string_agg(s, '|') from (select s from bt where s < 'a' order by s) q",
            " a|1|B|Z|_x",
        ),
        (
            "select string_agg(s, '|') from \
             (select s from bu where s between 'B' and 'z' order by s) q",
            "B|_x|a|z",
        ),
        ("select s from bu order by s desc limit 2", "é,z"),
        (
            "select string_agg(s, '|') from (select s from bf where s collate pg_unicode_fast > 'Z' \
             order by s collate pg_unicode_fast) q",
            "_x|a|z|é",
        ),
        (
            "select string_agg(s, '|' order by s collate mybu) \
             from (values ('a'),('B'),('_x'),('é'),('z')) t(s)",
            "B|_x|a|z|é",
        ),
        (
            "select upper('ß' collate mybf), upper('ß' collate mybu)",
            "SS|ß",
        ),
        (
            "select collname, collprovider, colllocale from pg_collation \
             where collname in ('mybu','mybf') order by 1",
            "mybf|b|PG_UNICODE_FAST,mybu|b|C.UTF-8",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
