//! 9.2.0 — PostgreSQL's ICU collations (`en-US-x-icu`, `und-x-icu`,
//! `unicode`, and what `CREATE COLLATION ... (provider = icu)` makes)
//! order as ICU does with its default attributes: punctuation and spaces
//! carry a primary weight and sort before digits and letters. They were
//! ordered as the glibc `en_US` collation, which ignores punctuation until
//! a fourth level. The libc collations must not change. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::common;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const VALUES: &str = "('a'),('B'),('c'),('_x'),('b'),('A'),('-a'),('a b'),('ab'),('a-b'),\
     ('a_b'),('1'),('10'),('9'),('é'),('e'),(' z'),('$5'),('Ab'),('aB'),('zz'),('Z'),('.'),\
     ('#1'),('e\u{301}'),('ä'),('ae'),('ß'),('ss'),('a+'),('a~')";

const ICU_ORDER: &str = " z|_x|-a|.|#1|$5|1|10|9|a|A|ä|a b|a_b|a-b|a+|a~|ab|aB|Ab|ae|b|B|c|\
     e|e\u{301}|é|ss|ß|Z|zz";

const LIBC_ORDER: &str = ".|$5|#1|1|10|9|-a|a|a+|a~|A|ä|a b|a-b|a_b|ab|aB|Ab|ae|b|B|c|\
     e|e\u{301}|é|ss|ß|_x| z|Z|zz";

const ICU_BELOW_B: &str = " z|_x|-a|.|#1|$5|1|10|9|a|A|ä|a b|a_b|a-b|a+|a~|ab|aB|Ab|ae";

#[test]
fn icu_collations_order_as_pg() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    ok(&mut s, "create table t (s text)");
    ok(&mut s, &format!("insert into t values {VALUES}"));
    let agg = |c: &str| format!("select string_agg(s, '|' order by s collate {c}) from t");
    for (c, want) in [
        ("\"en-US-x-icu\"", ICU_ORDER),
        ("\"und-x-icu\"", ICU_ORDER),
        ("\"unicode\"", ICU_ORDER),
        ("\"en_US\"", LIBC_ORDER),
        ("\"en_US.utf8\"", LIBC_ORDER),
    ] {
        assert_eq!(one(&mut s, &agg(c)), want, "{c}");
    }
    assert_eq!(
        one(&mut s, &agg("\"sv-SE-x-icu\"")),
        " z|_x|-a|.|#1|$5|1|10|9|a|A|a b|a_b|a-b|a+|a~|ab|aB|Ab|ae|b|B|c|\
         e|e\u{301}|é|ss|ß|Z|zz|ä"
    );
    assert_eq!(
        one(&mut s, "select string_agg(s, '|' order by s) from t"),
        LIBC_ORDER
    );
    for (sql, want) in [
        (
            "select string_agg(s, '|' order by s collate \"C\") from t \
             where s < 'b' collate \"und-x-icu\"",
            " z|#1|$5|-a|.|1|10|9|A|Ab|_x|a|a b|a+|a-b|aB|a_b|ab|ae|a~|ä",
        ),
        (
            "select string_agg(s, '|' order by s collate \"C\") from t \
             where s < 'b' collate \"en_US\"",
            "#1|$5|-a|.|1|10|9|A|Ab|a|a b|a+|a-b|aB|a_b|ab|ae|a~|ä",
        ),
        (
            "select '_Z' < 'Z' collate \"en-US-x-icu\", 'a_b' < 'a-b' collate \"en-US-x-icu\", \
             'a_b' < 'a-b' collate \"en_US\", ' z' < '_x' collate \"und-x-icu\"",
            "t|t|f|t",
        ),
        (
            "select 'a' = 'A' collate \"und-x-icu\", 'e\u{301}' = 'é' collate \"und-x-icu\", \
             'e\u{301}' < 'é' collate \"und-x-icu\"",
            "f|f|t",
        ),
        // a zero-width space is ignorable at every level: ICU calls the two
        // values equal and the bytes decide, with no punctuation level between
        (
            "select 'ab' < 'a\u{200B}b' collate \"und-x-icu\", 'ab' = 'a\u{200B}b' collate \"und-x-icu\"",
            "t|f",
        ),
        (
            "select string_agg(v, '|' order by v collate \"en-US-x-icu\") \
             from (values ('a\u{200B}b'), ('ab'), ('\u{200B}ab')) x(v)",
            "ab|a\u{200B}b|\u{200B}ab",
        ),
        (
            "select min(s collate \"en-US-x-icu\"), max(s collate \"en-US-x-icu\") from t",
            " z|zz",
        ),
        (
            "select least('_x' collate \"und-x-icu\", 'a'), greatest('_x' collate \"und-x-icu\", 'a')",
            "_x|a",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn icu_columns_indexes_and_created_collations_order_as_pg() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "create collation icu_en (provider = icu, locale = 'en_US')",
        "create collation icu_de (provider = icu, locale = 'de')",
        "create collation libc_en (provider = libc, locale = 'en_US.utf8')",
        "create table c (s text collate \"en-US-x-icu\")",
        "create table d (s text collate icu_en)",
        "create table l (s text collate libc_en)",
        "create table z (s text collate \"en-US-x-icu\")",
        "insert into z values ('ab'), ('a\u{200B}b'), ('\u{200B}ab'), ('aB'), ('Ab'), ('ac'), ('aa')",
        "create index on z (s)",
    ] {
        ok(&mut s, sql);
    }
    for t in ["c", "d", "l"] {
        ok(&mut s, &format!("insert into {t} values {VALUES}"));
        ok(&mut s, &format!("create index on {t} (s)"));
    }
    assert_eq!(
        one(
            &mut s,
            "select collname, collprovider, colllocale from pg_collation \
             where collname in ('icu_en', 'icu_de') order by 1"
        ),
        "icu_de|i|de,icu_en|i|en-US"
    );
    for (sql, want) in [
        ("select string_agg(s, '|' order by s) from c", ICU_ORDER),
        ("select string_agg(s, '|' order by s) from d", ICU_ORDER),
        ("select string_agg(s, '|' order by s) from l", LIBC_ORDER),
        (
            "select string_agg(s, '|' order by s collate icu_de) from l",
            ICU_ORDER,
        ),
        (
            "select string_agg(s, '|' order by s collate libc_en) from c",
            LIBC_ORDER,
        ),
        ("select min(s), max(s) from c", " z|zz"),
        ("select min(s), max(s) from l", ".|zz"),
        (
            "select string_agg(s, '|') from (select s from c where s < 'b' order by s) q",
            ICU_BELOW_B,
        ),
        (
            "select string_agg(s, '|') from (select s from d where s < 'b' order by s) q",
            ICU_BELOW_B,
        ),
        (
            "select string_agg(s, '|') from (select s from c \
             where s between '-a' and 'ab' order by s) q",
            "-a|.|#1|$5|1|10|9|a|A|ä|a b|a_b|a-b|a+|a~|ab",
        ),
        (
            "select string_agg(s, '|' order by s collate \"C\") from l where s < 'b'",
            "#1|$5|-a|.|1|10|9|A|Ab|a|a b|a+|a-b|aB|a_b|ab|ae|a~|ä",
        ),
        // the index key orders values ICU calls equal by their bytes, as the
        // comparison does
        (
            "select string_agg(s, '|') from (select s from z \
             where s > 'ab' and s < 'ac' order by s) q",
            "a\u{200B}b|\u{200B}ab|aB|Ab",
        ),
        (
            "select string_agg(s, '|') from (select s from z where s >= 'ab' order by s) q",
            "ab|a\u{200B}b|\u{200B}ab|aB|Ab|ac",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
