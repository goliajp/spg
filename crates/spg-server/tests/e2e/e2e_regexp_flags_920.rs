//! 9.2.0 — the option letters of the regexp functions and of an embedded
//! `(?…)` group. SPG used to honour only `i` (and `g` where it applies) and
//! drop every other letter: `regexp_match(E'a\nb', '^b', 'n')` is `{b}` on
//! PostgreSQL 18.6 and was NULL, `regexp_count('a.b axb', 'a.b', 1, 'q')` is
//! 1 and was 2, an unknown letter raised nothing, and `g` on a function that
//! does not take it was ignored. The `b` option (and `e` as a function flag,
//! which PostgreSQL 18.6 compiles the same way) and the embedded `(?e)` now
//! read basic and extended syntax. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_copy_903::{rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const NL_AB: &str = "{\"a\nb\"}";

type Cases = Vec<(&'static str, String)>;

#[test]
fn regexp_option_letters_match_postgres() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    let answers = [
        newline_cases(),
        literal_and_layout_cases(),
        option_cases(),
        posix_cases(),
    ];
    for (sql, want) in answers.into_iter().flatten() {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
    for (sql, want) in [error_cases(), posix_error_cases()].into_iter().flatten() {
        let got = run(&mut s, sql, "").error;
        assert_eq!(got.as_deref(), Some(want.as_str()), "{sql}");
    }
}

/// n (= m) is p plus w; s undoes both
fn newline_cases() -> Cases {
    let ab = NL_AB;
    vec![
        (
            r"SELECT regexp_match(E'a\nb', '^b'), regexp_match(E'a\nb', '^b', 'n'), regexp_match(E'a\nb', '^b', 'm'), regexp_match(E'a\nb', '^b', 'p'), regexp_match(E'a\nb', '^b', 'w'), regexp_match(E'a\nb', '^b', 's')",
            "|{b}|{b}||{b}|".into(),
        ),
        (
            r"SELECT regexp_match(E'a\nb', 'a$'), regexp_match(E'a\nb', 'a$', 'n'), regexp_match(E'a\nb', 'a$', 'p'), regexp_match(E'a\nb', 'a$', 'w')",
            "|{a}||{a}".into(),
        ),
        (
            r"SELECT regexp_match(E'a\nb', 'a.b'), regexp_match(E'a\nb', 'a.b', 'n'), regexp_match(E'a\nb', 'a.b', 'p'), regexp_match(E'a\nb', 'a.b', 'w'), regexp_match(E'a\nb', 'a.b', 's')",
            format!("{ab}|||{ab}|{ab}"),
        ),
        (
            r"SELECT regexp_match(E'a\nb', 'a[^x]b'), regexp_match(E'a\nb', 'a[^x]b', 'n'), regexp_match(E'a\nb', 'a[^x]b', 'p'), regexp_match(E'a\nb', 'a[^x]b', 'w')",
            format!("{ab}|||{ab}"),
        ),
        (
            r"SELECT regexp_match(E'a\nb', 'a[\n]b', 'n'), regexp_match(E'a\nb', E'a\\sb', 'n'), regexp_match(E'a\nb', E'a\\Sb', 'n'), regexp_match(E'a\nb', E'a\\Wb', 'n'), regexp_match(E'a\nb', E'a\\Db', 'n'), regexp_match(E'a\nb', 'a[^[:alpha:]]b', 'n')",
            format!("{ab}|{ab}||{ab}|{ab}|"),
        ),
        (
            r"SELECT regexp_match(E'a\nb', E'a[\\D]b', 'n'), regexp_match(E'a\nb', E'a[^\\d]b', 'n'), regexp_match(E'a\nb', '[^a]', 'n'), regexp_match(E'\n', '[^a]', 'p')",
            format!("{ab}||{{b}}|"),
        ),
        (
            r"SELECT regexp_match(E'a\nb', E'\\Ab', 'n'), regexp_match(E'a\nb', E'a\\Z', 'n'), regexp_match(E'a\n', 'a$', 'w'), regexp_match(E'a\n', 'a$', 'p'), regexp_match(E'\nb', '^b', 'w')",
            "||{a}||{b}".into(),
        ),
        (
            r"SELECT regexp_match(E'a\nb', '^b', 'ns'), regexp_match(E'a\nb', '^b', 'sn'), regexp_match(E'a\nb', '^b', 'np'), regexp_match(E'a\nb', '^b', 'pw'), regexp_match(E'a\nb', 'a.b', 'pw'), regexp_match(E'a\nb', 'a.b', 'wp'), regexp_match(E'a\nb', '^b', 'wp'), regexp_match(E'a\nb', 'a.b', 'ps')",
            format!("|{{b}}||{{b}}|{ab}|||{ab}"),
        ),
        (
            r"SELECT regexp_matches(E'x\ny\nz', '^.', 'gn')",
            "{x}\n{y}\n{z}".into(),
        ),
        (
            r"SELECT regexp_count(E'x\ny\nz', '^.', 1, 'n'), regexp_count(E'x\ny\nz', '.$', 1, 'w'), regexp_count(E'x\ny\nz', '.', 1, 'p')",
            "3|3|3".into(),
        ),
        (
            r"SELECT regexp_replace(E'x\ny', '^', '>', 'gn')",
            ">x\n>y".into(),
        ),
        (
            r"SELECT regexp_replace(E'x\ny', '$', '<', 'gw')",
            "x<\ny<".into(),
        ),
        (
            r"SELECT regexp_split_to_array(E'x\ny', '^', 'n'), regexp_split_to_array(E'x\ny', '$', 'n')",
            "{\"x\n\",y}|{x,\"\ny\"}".into(),
        ),
        (
            r"SELECT regexp_like(E'a\nb', '^b', 'n'), regexp_instr(E'a\nb', '^b', 1, 1, 0, 'n'), regexp_substr(E'a\nb', '^b', 1, 1, 'n')",
            "t|3|b".into(),
        ),
    ]
}

/// q makes the whole pattern a literal string; x drops unescaped white
/// space and #-comments
fn literal_and_layout_cases() -> Cases {
    vec![
        (
            "SELECT regexp_match('a.b', 'a.b', 'q'), regexp_match('axb', 'a.b', 'q'), regexp_count('a.b axb', 'a.b', 1, 'q')",
            "{a.b}||1".into(),
        ),
        (
            "SELECT regexp_match('a(b', 'a(b', 'q'), regexp_match('A.B', 'a.b', 'qi'), regexp_match('a.b', 'a.b', 'iq')",
            "{a(b}|{A.B}|{a.b}".into(),
        ),
        (
            "SELECT regexp_match('(?i)A', '(?i)A', 'q'), regexp_match('a', '(?i)A', 'q'), regexp_replace('a.b.c', '.', '-', 'gq'), regexp_split_to_array('a.b', '.', 'q')",
            "{(?i)A}||a-b-c|{a,b}".into(),
        ),
        ("SELECT regexp_matches('a.a', '.', 'qg')", "{.}".into()),
        (
            "SELECT regexp_match('a.b', 'a.b', 'qs'), regexp_match('a.b', 'a.b', 'qc'), regexp_match('a.b', 'a.b', 'qt'), regexp_match('axb', 'a.b', 'eq'), regexp_match('axb', 'a.b', 'bq'), regexp_match('a.b', 'a.b', 'nsq'), regexp_match('a.b', 'a.b', 'xtq')",
            "{a.b}|{a.b}|{a.b}|||{a.b}|{a.b}".into(),
        ),
        (
            "SELECT regexp_like('a.b', 'a.b', 'q'), regexp_like('axb', 'a.b', 'q')",
            "t|f".into(),
        ),
        (
            "SELECT regexp_match('a b c', 'a b c', 'x'), regexp_match('abc', 'a b c', 'x'), regexp_match('abc', 'a b c', 'xt'), regexp_match('abc', 'a b c', 'tx')",
            "|{abc}||{abc}".into(),
        ),
        (
            r"SELECT regexp_match('abc', E'a b # comment\nc', 'x'), regexp_match('a b', E'a\\ b', 'x'), regexp_match('a b', 'a[ ]b', 'x'), regexp_like('a b', 'a b', 'x')",
            "{abc}|{\"a b\"}|{\"a b\"}|f".into(),
        ),
        (
            "SELECT regexp_split_to_array('a b c', ' ', 'x'), regexp_split_to_array('a1b2c', '[ 0-9 ]', 'x')",
            "{a,\" \",b,\" \",c}|{a,b,c}".into(),
        ),
        (
            r"SELECT regexp_match('a#b', 'a#b', 'x'), regexp_match('a', 'a#b', 'x'), regexp_match('a#b', E'a\\#b', 'x'), regexp_match('a#b', 'a[#]b', 'x')",
            "{a}|{a}|{a#b}|{a#b}".into(),
        ),
        (
            "SELECT regexp_match('ab', 'a b {2}', 'x'), regexp_match('abb', 'a b {2}', 'x'), regexp_match('abb', 'a b{ 2 }', 'x'), regexp_match('ab', 'A B', 'xi'), regexp_match('AB', '(?c)a b', 'xi')",
            "|{abb}|{abb}|{ab}|".into(),
        ),
    ]
}

/// the later letter wins; embedded options open the pattern and apply after
/// the flags; g where it is taken; empty and NULL flags
fn option_cases() -> Cases {
    vec![
        (
            "SELECT regexp_match('aB', 'b', 'ic'), regexp_match('aB', 'b', 'ci'), regexp_match('aB', '(?c)b', 'i'), regexp_match('aB', '(?i)b', 'c')",
            "|{B}||{B}".into(),
        ),
        (
            "SELECT regexp_match('abc', '(?q)a.c'), regexp_match('a.c', '(?q)a.c'), regexp_match('a.c', '(?q)(?i)a.c'), regexp_match('(?i)A.C', '(?q)(?i)A.C')",
            "|{a.c}||{(?i)A.C}".into(),
        ),
        (
            r"SELECT regexp_match(E'a\nb', '(?n)a.b'), regexp_match(E'a\nb', '(?n)^b'), regexp_match(E'a\nb', '(?p)^b'), regexp_match(E'a\nb', '(?w)^b'), regexp_match(E'a\nb', '(?s)^b', 'n'), regexp_match('ab', '(?m)^b'), regexp_match(E'a\nb', '(?m)^b')",
            "|{b}||{b}|||{b}".into(),
        ),
        (
            "SELECT 'a b c' ~ '(?x)a b c', 'abc' ~ '(?x)a b c', 'ABC' ~* '(?c)abc', 'ab' ~ '(?q)a.', 'a.' ~ '(?q)a.', 'A.' ~* '(?q)a.'",
            "f|t|f|f|t|t".into(),
        ),
        (
            "SELECT regexp_match('abc', '(?xi)A B C'), regexp_match('abc', '(?ix)A B C'), regexp_match('ab', '(?x)a b', 't')",
            "{abc}|{abc}|{ab}".into(),
        ),
        (
            "SELECT regexp_match('a.b', '(?q)a.b', 'n'), regexp_match('a.b', '(?q)a.b', 'x'), regexp_match('a.b', '(?nq)a.b'), regexp_match('a.b', '(?qx)a.b'), regexp_match('aB', '(?qi)b'), regexp_match('a.b', '(?n)a.b', 'q')",
            "{a.b}|{a.b}|{a.b}|{a.b}|{B}|".into(),
        ),
        (
            "SELECT regexp_match('abc', '***=a.c'), regexp_match('a.c', '***=a.c'), regexp_match('abc', '***:(?i)ABC'), regexp_match('a.b', '***=a.b', 'n'), regexp_match('a b', '***=a b', 'x'), regexp_match('ab', '***:(?x)a b')",
            "|{a.c}|{abc}|{a.b}|{\"a b\"}|{ab}".into(),
        ),
        (
            r"SELECT substring(E'a\nb' from '(?n)^b'), substring(E'a\nb' from '(?q)a.b')",
            "b|".into(),
        ),
        (
            "SELECT regexp_replace('abcb', 'b', 'X', 'g'), regexp_replace('abcb', 'b', 'X', 1, 0, 'g'), regexp_replace('abcb', 'b', 'X', 1, 1, 'g'), regexp_replace('aXbx', 'x', '-', 'gi')",
            "aXcX|aXcX|aXcb|a-b-".into(),
        ),
        (
            "SELECT regexp_matches('abcb', 'b', 'gg')",
            "{b}\n{b}".into(),
        ),
        (
            "SELECT regexp_match('abc', 'B', ''), regexp_like('ab', 'b', ''), regexp_count('ab', 'b', 1, '')",
            "|t|1".into(),
        ),
        (
            "SELECT regexp_match('abc', 'B', null) IS NULL, regexp_like('abc', 'b', null) IS NULL, regexp_replace('ab', 'b', 'X', null) IS NULL, regexp_instr('ab', 'b', 1, 1, 0, null) IS NULL, regexp_split_to_array('ab', 'b', null) IS NULL, regexp_match(null, 'a', 'z') IS NULL",
            "t|t|t|t|t|t".into(),
        ),
        ("SELECT regexp_matches('ab', 'b', null)", String::new()),
    ]
}

fn error_cases() -> Cases {
    let bad_z = "22023: invalid regular expression option: \"z\"";
    let no_g = |f: &str| format!("22023: {f}() does not support the \"global\" option");
    let invarg = "2201B: invalid regular expression: invalid argument to regex function";
    let badopt = "2201B: invalid regular expression: invalid embedded option";
    let quant = "2201B: invalid regular expression: quantifier operand invalid";
    vec![
        ("SELECT regexp_match('abc', 'abc', 'z')", bad_z.into()),
        ("SELECT regexp_matches('abc', 'b', 'z')", bad_z.into()),
        ("SELECT regexp_replace('abc', 'b', 'X', 'z')", bad_z.into()),
        (
            "SELECT regexp_replace('ab', 'b', 'X', 1, 1, 'z')",
            bad_z.into(),
        ),
        ("SELECT regexp_count('abcb', 'b', 1, 'z')", bad_z.into()),
        ("SELECT regexp_like('abc', 'b', 'z')", bad_z.into()),
        (
            "SELECT regexp_instr('abcb', 'b', 1, 1, 0, 'z')",
            bad_z.into(),
        ),
        ("SELECT regexp_substr('abcb', 'b', 1, 1, 'z')", bad_z.into()),
        (
            "SELECT regexp_split_to_array('a b', ' ', 'z')",
            bad_z.into(),
        ),
        ("SELECT regexp_match('a', 'a', 'gz')", bad_z.into()),
        ("SELECT regexp_match('a', '(', 'z')", bad_z.into()),
        (
            "SELECT regexp_match('abc', 'B', 'I')",
            "22023: invalid regular expression option: \"I\"".into(),
        ),
        (
            "SELECT regexp_match('abc', 'B', ' i')",
            "22023: invalid regular expression option: \" \"".into(),
        ),
        ("SELECT regexp_match('abc', 'b', 'g')", no_g("regexp_match")),
        ("SELECT regexp_match('a', '(', 'g')", no_g("regexp_match")),
        ("SELECT regexp_match('a', 'a', 'qg')", no_g("regexp_match")),
        (
            "SELECT regexp_count('abcb', 'b', 1, 'g')",
            no_g("regexp_count"),
        ),
        ("SELECT regexp_like('abc', 'b', 'g')", no_g("regexp_like")),
        (
            "SELECT regexp_instr('abcb', 'b', 1, 1, 0, 'g')",
            no_g("regexp_instr"),
        ),
        (
            "SELECT regexp_substr('abcb', 'b', 1, 1, 'g')",
            no_g("regexp_substr"),
        ),
        (
            "SELECT regexp_split_to_array('a b', ' ', 'g')",
            no_g("regexp_split_to_array"),
        ),
        ("SELECT regexp_match('a b', 'a b', 'qx')", invarg.into()),
        ("SELECT regexp_match('a b', 'a b', 'xq')", invarg.into()),
        ("SELECT regexp_match('a.b', 'a.b', 'qn')", invarg.into()),
        ("SELECT regexp_match('a.b', 'a.b', 'qm')", invarg.into()),
        ("SELECT regexp_match('a.b', 'a.b', 'qw')", invarg.into()),
        (r"SELECT regexp_match(E'a\nb', 'a.b', 'pq')", invarg.into()),
        ("SELECT regexp_match('abc', '(?z)abc')", badopt.into()),
        ("SELECT regexp_match('ab', '(?ig)ab')", badopt.into()),
        ("SELECT regexp_match('ab', '(?i')", badopt.into()),
        ("SELECT regexp_match('abc', '(?)abc')", quant.into()),
        ("SELECT regexp_match('abc', '(?i)(?x)A B C')", quant.into()),
        ("SELECT regexp_match('abc', 'a(?i)BC')", quant.into()),
        ("SELECT regexp_match('xa', 'x(?P<n>a)')", quant.into()),
        ("SELECT regexp_match('xa', 'x(?z)a')", quant.into()),
    ]
}

/// basic syntax through b, e and (?b); extended through (?e)
fn posix_cases() -> Cases {
    let backslash = "{\"\\\\\"}";
    vec![
        (
            r"SELECT regexp_match('abc', 'a\(b\)c', 'b'), regexp_match('a(b)c', 'a(b)c', 'b'), regexp_match('aab', 'a\{2\}b', 'b'), regexp_match('a{2}b', 'a{2}b', 'b')",
            "{b}|{a(b)c}|{aab}|{\"a{2}b\"}".into(),
        ),
        (
            "SELECT regexp_match('a+b', 'a+b', 'b'), regexp_match('aab', 'a+b', 'b'), regexp_match('a?b', 'a?b', 'b'), regexp_match('a|b', 'a|b', 'b'), regexp_match('a', 'a|b', 'b')",
            "{a+b}||{a?b}|{a|b}|".into(),
        ),
        (
            r"SELECT regexp_match('aab', 'a*b', 'b'), regexp_match('*a', '*a', 'b'), regexp_match('x*a', 'x\(*a\)', 'b'), regexp_match('*a', '^*a', 'b')",
            "{aab}|{*a}|{*a}|{*a}".into(),
        ),
        (
            r"SELECT regexp_match('ab', '^ab$', 'b'), regexp_match('a^b', 'a^b', 'b'), regexp_match('a$b', 'a$b', 'b'), regexp_match('ab', '\(^a\)b', 'b'), regexp_match('ab', 'a\(b$\)', 'b')",
            "{ab}|{a^b}|{a$b}|{a}|{b}".into(),
        ),
        (
            r"SELECT regexp_match('aa', 'a\(a\)\1', 'b'), regexp_match('aa', '\(a\)\1', 'b'), regexp_match('a b', E'\\<b', 'b'), regexp_match('ab', E'\\<b', 'b'), regexp_match('a b', E'a\\>', 'b'), regexp_match('ab', E'a\\>', 'b')",
            "|{a}|{b}||{a}|".into(),
        ),
        (
            r"SELECT regexp_match('d', E'\\d', 'b'), regexp_match('.', E'\\.', 'b'), regexp_match('a', '.', 'b'), regexp_match('d', E'[\\d]', 'b'), regexp_match('\', E'[\\d]', 'b')",
            format!("{{d}}|{{.}}|{{a}}|{{d}}|{backslash}"),
        ),
        (
            r"SELECT regexp_match('aB', 'b', 'bi'), regexp_match(E'a\nb', '^b', 'bn'), regexp_match('ab', 'a b', 'bx'), regexp_match('ab', '(?i)AB', 'b'), regexp_match('ab', '***:(?i)AB', 'b')",
            "{B}|{b}|{ab}||{ab}".into(),
        ),
        (
            r"SELECT regexp_match('ab', '(?b)a\(b\)'), 'aB' ~ '(?bi)a\(b\)', regexp_match('ab', 'a\{1,2\}b', 'b'), regexp_match('aaab', 'a\{1,2\}b', 'b'), regexp_match('ab', 'a\{1,\}b', 'b')",
            "{b}|t|{ab}|{aab}|{ab}".into(),
        ),
        (
            r"SELECT regexp_replace('abc', '\(b\)', '[\1]', 'b'), regexp_replace('abc', '(b)', '[\1]', 'e'), regexp_match('abc', 'a\(b\)\(c\)', 'b'), regexp_split_to_array('a+b+c', '+', 'b'), regexp_count('a.b.c', '.', 1, 'b')",
            "a[b]c|abc|{b,c}|{a,b,c}|5".into(),
        ),
        (
            "SELECT regexp_match('ab', 'a|b', 'e'), regexp_match('aab', 'a{2}b', 'e'), regexp_match('a{b', 'a{b', 'e'), regexp_match('abc', '(b)', 'e'), regexp_match('*a', '*a', 'e')",
            "||{\"a{b\"}||{*a}".into(),
        ),
        (
            r"SELECT regexp_match('ad', E'a\\d', 'e'), regexp_match('a1', E'a\\d', 'e'), regexp_match('a?b', 'a+?b', 'e'), regexp_match('a.b', '***=a.b', 'e'), regexp_match('ab', '***:a(?:b)', 'e')",
            "{ad}|||{a.b}|{ab}".into(),
        ),
        (
            "SELECT regexp_match('ab', '^ab$', 'e'), regexp_match('a^b', 'a^b', 'e'), regexp_match('a$b', 'a$b', 'e'), regexp_match('ab', '(?i)AB', 'e'), regexp_match('a.b', 'a.b', 'qb'), regexp_match('axb', 'a.b', 'qb'), regexp_match('axb', 'a.b', 'qe')",
            "{ab}|{a^b}|{a$b}||{a.b}|{axb}|{axb}".into(),
        ),
        (
            "SELECT regexp_match('ab', '(?e)a|b'), regexp_match('aab', '(?e)a{2}b'), regexp_match('a{b', '(?e)a{b'), regexp_match('abc', '(?e)(b)'), regexp_match('aab', '(?e)a+b')",
            "{a}|{aab}|{\"a{b\"}|{b}|{aab}".into(),
        ),
        (
            r"SELECT regexp_match('d', E'(?e)[\\d]'), regexp_match('\', E'(?e)[\\d]'), regexp_match('1', E'(?e)[\\d]'), regexp_match('aa', E'(?e)(a)\\1'), regexp_match('a1', E'(?e)(a)\\1')",
            format!("{{d}}|{backslash}|||{{a}}"),
        ),
        (
            r"SELECT regexp_match('y', E'(?e)\\y'), regexp_match('a.b', E'(?e)a\\.b'), regexp_match('axb', E'(?e)a\\.b'), regexp_match('n', E'(?e)\\n'), regexp_match('d', E'(?e)\\d'), regexp_match('1', E'(?e)\\d')",
            "{y}|{a.b}||{n}|{d}|".into(),
        ),
        (
            r"SELECT regexp_match('ab', '(?e)^ab$'), regexp_match('a^b', '(?e)a^b'), regexp_match('a$b', '(?e)a$b'), regexp_match('a', '(?e)[[:alpha:]]'), regexp_match('x', E'(?e)\\x78')",
            "{ab}|||{a}|".into(),
        ),
        (
            r"SELECT regexp_match('a b', E'(?e)\\<b'), regexp_match('a b', E'(?e)\\mb'), regexp_match('ab', '(?e)()b'), regexp_replace('abc', '(?e)(b)', '[\1]'), regexp_match('bc', '(?e)(b|c)+')",
            "||{\"\"}|a[b]c|{c}".into(),
        ),
    ]
}

fn posix_error_cases() -> Cases {
    let quant = "2201B: invalid regular expression: quantifier operand invalid";
    let braces = "2201B: invalid regular expression: braces {} not balanced";
    vec![
        (
            r"SELECT regexp_match('aa', E'(a)\\1', 'e')",
            "2201B: invalid regular expression: invalid backreference number".into(),
        ),
        (
            r"SELECT regexp_match('{', '{', 'b'), regexp_match('a{', 'a\{', 'b')",
            braces.into(),
        ),
        (
            "SELECT regexp_match('a{', '(?e)a{'), regexp_match('a{1', '(?e)a{1'), regexp_match('a{,2}', '(?e)a{,2}')",
            braces.into(),
        ),
        (
            "SELECT regexp_match('a?b', '(?e)a+?b'), regexp_match('ab', '(?e)a+?b'), regexp_match('aab', '(?e)a*?b')",
            quant.into(),
        ),
        ("SELECT regexp_match('ab', '(?e)a(?:b)')", quant.into()),
        ("SELECT regexp_match('ab', '(?e)a(?=b)')", quant.into()),
        ("SELECT regexp_match('*a', '(?e)*a')", quant.into()),
        (
            "SELECT regexp_match('ab', '(?e)a**b'), regexp_match('ab', '(?e)a+*b')",
            quant.into(),
        ),
        (
            r"SELECT regexp_match('a+', E'(?e)a\\+'), regexp_match('a', '(?e)a{1}{2}')",
            quant.into(),
        ),
        (
            r"SELECT regexp_match('ab', '(?ei)AB'), regexp_match(E'a\nb', '(?en)^b'), regexp_match('ab', '(?ex)a b'), regexp_match('ab', '(?e)(?i)AB')",
            quant.into(),
        ),
        (
            r"SELECT regexp_match('ab', E'(?e)a\\')",
            "2201B: invalid regular expression: invalid escape \\ sequence".into(),
        ),
    ]
}
