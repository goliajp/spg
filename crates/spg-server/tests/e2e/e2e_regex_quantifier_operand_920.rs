//! 9.2.0 — a regular-expression quantifier with no operand. PostgreSQL 18.6
//! refuses `*`, `+`, `?` or a `{m,n}` bound at the start of a pattern or a
//! branch, right after another quantifier, and right after a constraint
//! (`^`, `$`, `\m`, a lookahead), with 2201B `quantifier operand invalid`.
//! SPG read such a `*` as a literal character and answered NULL for
//! `regexp_match('abc', '***abc')`. A lazy `?` after a quantifier, a `{`
//! that opens no bound, and a `(?#…)` comment before a quantifier stay
//! accepted. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_copy_903::{rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const INVALID: &str = "2201B: invalid regular expression: quantifier operand invalid";

#[test]
fn quantifier_without_operand_matches_postgres() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    for pat in [
        "***abc",
        "*abc",
        "+abc",
        "?abc",
        "{2}abc",
        "a**",
        "a+*",
        "a*+",
        "a?*",
        "a*??",
        "a{1}*",
        "a{1}{2}",
        "a*{2}",
        "(*a)",
        "(+a)",
        "(?:*a)",
        "x|*a",
        "^*a",
        "^+a",
        "a$*",
        r"\m*a",
        "(?=a)*a",
        "***:*abc",
        "(?i)*abc",
        "(?x) *abc",
        "[a]**",
        ".**",
    ] {
        let sql = format!("SELECT regexp_match('abc', '{pat}')");
        let got = run(&mut s, &sql, "").error;
        assert_eq!(got.as_deref(), Some(INVALID), "{sql}");
    }
    for sql in [
        "SELECT 'abc' ~ '*abc'",
        "SELECT 'abc' ~* '+abc'",
        "SELECT 'abc' SIMILAR TO '*abc'",
        "SELECT regexp_replace('abc', '*b', 'x')",
        "SELECT regexp_count('abc', '?b')",
        "SELECT regexp_like('abc', '*b')",
        "SELECT regexp_split_to_array('abc', '*b')",
        "SELECT substring('abc' from '*b')",
    ] {
        let got = run(&mut s, sql, "").error;
        assert_eq!(got.as_deref(), Some(INVALID), "{sql}");
    }
    for (sql, want) in [
        ("SELECT regexp_match('abc', '{abc')", ""),
        ("SELECT regexp_match('abc', 'a*?')", "{\"\"}"),
        ("SELECT regexp_match('abc', 'a+?')", "{a}"),
        ("SELECT regexp_match('abc', 'a??')", "{\"\"}"),
        ("SELECT regexp_match('abc', 'a{1}?')", "{a}"),
        ("SELECT regexp_match('abc', 'a(?#c)*')", "{a}"),
        ("SELECT regexp_match('*abc', '***=*abc')", "{*abc}"),
        ("SELECT regexp_match('*abc', '*abc', 'q')", "{*abc}"),
        ("SELECT regexp_match('*abc', '(?q)*abc')", "{*abc}"),
        ("SELECT regexp_match('*abc', '(?b)*abc')", "{*abc}"),
        ("SELECT regexp_match('*abc', '*abc', 'b')", "{*abc}"),
        ("SELECT regexp_match('*abc', '*abc', 'e')", "{*abc}"),
        ("SELECT regexp_match('*abc', '(?x)a *')", "{\"\"}"),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
