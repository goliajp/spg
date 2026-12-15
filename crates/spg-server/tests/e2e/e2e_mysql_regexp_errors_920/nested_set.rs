//! Sets inside a bracket expression of MySQL's regexp functions, as MySQL
//! 9.7.4 answers them over the text protocol and prepared: a `[` opens a
//! nested set, `&&` and `--` intersect and take away, a case-insensitive
//! match folds a set at its `]`, before it is negated and after its
//! operators, and nesting 100 deep is refused.

use std::net::TcpStream;

use super::result_values::{Error, Prepared, prepared};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_parts, read_packet, read_rows, send_query, spawn,
};

pub(super) type Answer = Result<&'static str, Error>;

/// The one string `sql` answers, or its error, the same over both protocols.
pub(super) fn answer(s: &mut TcpStream, sql: &str) -> Result<String, Error> {
    let prepared = match prepared(s, sql) {
        Prepared::Rows(_, _, rows) => Ok(rows[0][0].clone().unwrap()),
        Prepared::Execute(e) => Err(e),
        other @ Prepared::Prepare(_) => panic!("{sql}: refused at prepare: {other:?}"),
    };
    send_query(s, sql);
    let (_, head) = read_packet(s);
    let text = if head[0] == 0xff {
        Err(err_parts(&head))
    } else {
        Ok(read_rows(s, &head)[0][0].clone().unwrap())
    };
    assert_eq!(text, prepared, "{sql}: text and prepared differ");
    text
}

fn check(db: &str, cases: &[(&str, Answer)]) {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    for (sql, want) in cases {
        let want = want.clone().map(str::to_string);
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
}

/// Each case is a pattern, its match type, the subjects, and what
/// `regexp_like` answers for each of them, one digit after another.
pub(super) fn likes(db: &str, cases: &[(&str, &str, &[&str], Answer)]) {
    let quoted = |s: &str| {
        let s = s.replace('\\', "\\\\").replace('\'', "''");
        format!("'{s}'")
    };
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    for (pattern, match_type, subjects, want) in cases {
        let calls: Vec<String> = subjects
            .iter()
            .map(|subject| {
                let (subject, pattern) = (quoted(subject), quoted(pattern));
                match *match_type {
                    "" => format!("regexp_like({subject},{pattern})"),
                    flags => format!("regexp_like({subject},{pattern},'{flags}')"),
                }
            })
            .collect();
        let sql = format!("SELECT concat({})", calls.join(", "));
        let want = want.clone().map(str::to_string);
        assert_eq!(answer(&mut s, &sql), want, "{pattern:?} {match_type:?}");
    }
}

pub(super) fn error(code: u16, message: &str) -> Answer {
    Err((code, "HY000".to_string(), message.to_string()))
}

pub(super) fn unclosed() -> Answer {
    error(
        3696,
        "The regular expression contains an unclosed bracket expression.",
    )
}

pub(super) fn reversed() -> Answer {
    error(
        3697,
        "The regular expression contains an [x-y] character range where x comes after y.",
    )
}

pub(super) fn syntax_at(line: u32, character: u32) -> Answer {
    error(
        3688,
        &format!("Syntax error in regular expression on line {line}, character {character}."),
    )
}

fn syntax(character: u32) -> Answer {
    syntax_at(1, character)
}

pub(super) fn unbalanced() -> Answer {
    error(3691, "Mismatched parenthesis in regular expression.")
}

fn too_deep() -> Answer {
    error(3687, "Internal error in the regular expression library.")
}

#[test]
fn mysql_regexp_bracket_inside_a_bracket_expression_is_a_set() {
    check(
        "regexp_nested_set",
        &[
            (
                "SELECT concat(regexp_like('b','^[a[b]]$'), regexp_like('[','^[a[b]]$'), \
                 regexp_like(']','^[a[b]]$'), regexp_like('a','^[a[b]]$'), regexp_like('B','^[a[b]]$'))",
                Ok("10011"),
            ),
            (
                "SELECT concat(regexp_like('c','^[^[ab]]$'), regexp_like('a','^[^[ab]]$'), \
                 regexp_like('c','^[[^ab]x]$'), regexp_like('x','^[[^ab]x]$'), regexp_like('a','^[[^ab]x]$'))",
                Ok("10110"),
            ),
            (
                "SELECT concat(regexp_like('x','^[[:alpha:][0-9]]$'), regexp_like('5','^[[:alpha:][0-9]]$'))",
                Ok("11"),
            ),
            // a `-` before or after a nested set is itself
            (
                "SELECT concat(regexp_like('z','^[[a-c]-z]$'), regexp_like('-','^[[a-c]-z]$'), \
                 regexp_like('m','^[[a-c]-z]$'), regexp_like('-','^[a-[b]]$'), regexp_like('b','^[a-[b]]$'), \
                 regexp_like('c','^[a-[b]]$'), regexp_like('-','^[[a]-]$'), regexp_like('&','^[a&[b]]$'))",
                Ok("11011011"),
            ),
            // `[:` opens a class only when a `:]` ends its name
            (
                "SELECT concat(regexp_like('a','^[[:a:b]c]$'), regexp_like(':','^[[:a:b]c]$'), \
                 regexp_like('c','^[[:a:b]c]$'), regexp_like('[','^[[:a:b]c]$'), regexp_like(':','^[[::]]$'))",
                Ok("11101"),
            ),
            ("SELECT regexp_like('[','^[[]$')", unclosed()),
            ("SELECT regexp_like('a','^[[:]$')", unclosed()),
            ("SELECT regexp_like('a','^[[]a]$')", unclosed()),
            ("SELECT regexp_like('a','^[a-[]$')", unclosed()),
            ("SELECT regexp_like('a','^[a&&[]]$')", unclosed()),
            (
                "SELECT regexp_replace('a[b','[a[](?<n>b)','<${n}>')",
                unclosed(),
            ),
        ],
    );
}

/// Ignoring case, a negated nested set leaves out both cases of what it
/// names, as `[^ab]` does.
#[test]
fn mysql_regexp_folds_case_inside_a_negated_nested_set() {
    check(
        "regexp_nested_set_case",
        &[
            (
                "SELECT concat(regexp_like('A','^[[^ab]x]$'), regexp_like('B','^[[^ab]x]$'), \
                 regexp_like('X','^[[^ab]x]$'), regexp_like('C','^[[^ab]x]$'))",
                Ok("0011"),
            ),
            (
                "SELECT concat(regexp_like('A','^[[^ab]x]$','c'), regexp_like('B','^[[^ab]x]$','c'), \
                 regexp_like('a','^[[^ab]x]$','i'))",
                Ok("110"),
            ),
            (
                "SELECT concat(regexp_like('a','^[^[^ab]]$'), regexp_like('A','^[^[^ab]]$'), \
                 regexp_like('B','^[^[^ab]]$'), regexp_like('c','^[^[^ab]]$'), regexp_like('C','^[^[^ab]]$'))",
                Ok("11100"),
            ),
            (
                "SELECT concat(regexp_like('A','^[[^ab]]$'), regexp_like('a','^[[^ab]]$'), \
                 regexp_like('S','^[[^s]]$'), regexp_like('ſ','^[[^s]]$'), regexp_like('K','^[[^k]]$'))",
                Ok("00000"),
            ),
        ],
    );
}

/// Ignoring case, `&&` and `--` compare the characters as written, those
/// of a nested set or a named class with both cases, and the result is
/// then folded.
#[test]
fn mysql_regexp_folds_case_after_set_operators() {
    check(
        "regexp_set_operators_case",
        &[
            (
                "SELECT concat(regexp_like('a','^[A--a]$'), regexp_like('A','^[A--a]$'), \
                 regexp_like('a','^[A--[a]]$'), regexp_like('A','^[A--[a]]$'), \
                 regexp_like('a','^[a&&A]$'), regexp_like('A','^[a&&A]$'), \
                 regexp_like('a','^[A&&[a]]$'), regexp_like('A','^[A&&[a]]$'))",
                Ok("11000011"),
            ),
            (
                "SELECT concat(regexp_like('A','^[A--a]$','c'), regexp_like('a','^[A--a]$','c'), \
                 regexp_like('A','^[A--[a]]$','c'), regexp_like('a','^[A&&[a]]$','c'))",
                Ok("1010"),
            ),
            (
                "SELECT concat(regexp_like('a','^[^A--a]$'), regexp_like('b','^[^A--a]$'), \
                 regexp_like('a','^[[A--a]&&a]$'), regexp_like('a','^[Aab--a&&a]$'), \
                 regexp_like('a','^[^[A--a]]$'), regexp_like('b','^[^[A--a]]$'))",
                Ok("011001"),
            ),
            (
                "SELECT concat(regexp_like('k','^[a-zA-Z--k]$'), regexp_like('k','^[a-z--k]$'), \
                 regexp_like('k','^[[:alpha:]--k]$'), regexp_like('k','^[\\\\w--k]$'), \
                 regexp_like('q','^[a-z&&[:upper:]]$'), regexp_like('q','^[a-z&&A-Z]$'), \
                 regexp_like('s','^[s--ſ]$'), regexp_like('ß','^[[ß]&&[ẞ]]$'), regexp_like('é','^[Éé--é]$'))",
                Ok("101110111"),
            ),
        ],
    );
}

/// A chain of operators is as long as the pattern: it nests nothing.
#[test]
fn mysql_regexp_long_chain_of_set_operators() {
    check(
        "regexp_set_operators_long",
        &[
            (
                "SELECT concat(regexp_like('a', concat('^[a', repeat('&&a', 50000), ']$')))",
                Ok("1"),
            ),
            (
                "SELECT concat(regexp_like('a', concat('^[a', repeat('--b', 50000), ']$')))",
                Ok("1"),
            ),
            (
                "SELECT concat(regexp_like('c', concat('^[', repeat('[c]-[d]', 5000), ']$'), 'c'))",
                Ok("1"),
            ),
        ],
    );
}

#[test]
fn mysql_regexp_set_intersection_and_difference() {
    check(
        "regexp_set_operators",
        &[
            (
                "SELECT concat(regexp_like('e','^[a-z&&[aeiou]]$'), regexp_like('b','^[a-z&&[aeiou]]$'), \
                 regexp_like('e','^[[a-z]&&[aeiou]]$'), regexp_like('b','^[a-z&&aeiou]$'), \
                 regexp_like('0','^[a-z&&a0]$'), regexp_like('a','^[a-z&&a0]$'))",
                Ok("101001"),
            ),
            (
                "SELECT concat(regexp_like('a','^[ab&&bc]$'), regexp_like('b','^[ab&&bc]$'), \
                 regexp_like('a','^[a&&b]$'), regexp_like('&','^[a&]$'), regexp_like('&','^[a&&&b]$'), \
                 regexp_like('&','^[a&&&]$'), regexp_like('b','^[[ab]&&[bc]]$'))",
                Ok("0101001"),
            ),
            (
                "SELECT concat(regexp_like('b','^[a-z--[aeiou]]$'), regexp_like('e','^[a-z--[aeiou]]$'), \
                 regexp_like('e','^[a-z--aeiou]$'), regexp_like('a','^[a--b]$'), regexp_like('-','^[a--b]$'), \
                 regexp_like('a','^[[ab]--[bc]]$'), regexp_like('b','^[[ab]--[bc]]$'))",
                Ok("1001010"),
            ),
            // left to right, each operator taking the members up to the next
            (
                "SELECT concat(regexp_like('b','^[a-z&&[a-m]--[aeiou]]$'), regexp_like('n','^[a-z&&[a-m]--[aeiou]]$'), \
                 regexp_like('a','^[a-z--[aeiou]&&[a-m]]$'), regexp_like('n','^[a-z--[aeiou]&&[a-m]]$'), \
                 regexp_like('a','^[a-z&&[aeiou]&&[a-c]]$'), regexp_like('e','^[a-z&&[aeiou]&&[a-c]]$'), \
                 regexp_like('e','^[^a-z&&[aeiou]]$'), regexp_like('1','^[^a-z&&[aeiou]]$'))",
                Ok("10001001"),
            ),
            // a single `-` or `&` is itself
            (
                "SELECT concat(regexp_like('-','^[a---b]$'), regexp_like('a','^[a---b]$'), \
                 regexp_like('-','^[a-c--e]$'), regexp_like('b','^[a-c--e]$'), regexp_like('-','^[a-c-e]$'), \
                 regexp_like('d','^[a-c-e]$'), regexp_like('-','^[a-]$'), regexp_like('-','^[a-z-a]$'))",
                Ok("01011011"),
            ),
            // right after an operator, `&&` and `--` are members
            (
                "SELECT concat(regexp_like('a','^[a&&&&b]$'), regexp_like('a','^[a&&--b]$'), \
                 regexp_like('a','^[a--&&b]$'))",
                Ok("011"),
            ),
            (
                "SELECT concat(regexp_like('&','^[a\\\\&&b]$'), regexp_like('a','^[a&&\\\\w]$'), \
                 regexp_like('1','^[\\\\w--\\\\d]$'), regexp_like('a','^[\\\\w--\\\\d]$'), \
                 regexp_like('a','^[a&&[:alpha:]]$'), regexp_like('1','^[a-z0-9--[:digit:]]$'))",
                Ok("110110"),
            ),
            (
                "SELECT concat(regexp_like('E','^[a-z--[aeiou]]$'), regexp_like('B','^[a-z--[aeiou]]$'), \
                 regexp_like('E','^[a-z&&[aeiou]]$'), regexp_like('A','^[a-z&&[^b]]$'), \
                 regexp_like('B','^[a-z&&[^b]]$'), regexp_like('B','^[a-z--b]$'), regexp_like('A','^[[^a]--x]$'))",
                Ok("0111000"),
            ),
        ],
    );
}

/// Right after a set a single `-` or `&` before another set is an operator
/// too, binding tighter than `--` and `&&`; a sign that is none joins the
/// set such an operator took.
#[test]
fn mysql_regexp_single_sign_between_sets_is_an_operator() {
    check(
        "regexp_set_signs",
        &[
            (
                "SELECT concat(regexp_like('a','^[[a-c]-[b]]$'), regexp_like('b','^[[a-c]-[b]]$'), \
                 regexp_like('c','^[[a-c]-[b]]$'), regexp_like('-','^[[a-c]-[b]]$'), \
                 regexp_like('b','^[x[a-c]-[b]]$'), regexp_like('c','^[x[a-c]-[b]]$'), \
                 regexp_like('x','^[x[a-c]-[b]]$'), regexp_like('a','^[b[a-c]-[b]]$'), \
                 regexp_like('b','^[b[a-c]-[b]]$'), regexp_like('a','^[[a-c]-[b]b]$'), \
                 regexp_like('b','^[[a-c]-[b]b]$'), regexp_like('b','^[[a]b-[c]]$'), \
                 regexp_like('c','^[[a]b-[c]]$'), regexp_like('-','^[[a]b-[c]]$'))",
                Ok("10100111011111"),
            ),
            (
                "SELECT concat(regexp_like('a','^[[a-c]&[^b]]$'), regexp_like('b','^[[a-c]&[^b]]$'), \
                 regexp_like('c','^[[a-c]&[^b]]$'), regexp_like('a','^[[a-c]-[b]&[c]]$'), \
                 regexp_like('b','^[[a-c]-[b]&[c]]$'), regexp_like('c','^[[a-c]-[b]&[c]]$'), \
                 regexp_like('a','^[[:alpha:]-[b]]$'), regexp_like('b','^[[:alpha:]-[b]]$'), \
                 regexp_like('a','^[[a5]-[:digit:]]$'), regexp_like('5','^[[a5]-[:digit:]]$'), \
                 regexp_like('b','^[\\\\w-[b]]$'), regexp_like('-','^[\\\\w-[b]]$'))",
                Ok("101001101011"),
            ),
            (
                "SELECT concat(regexp_like('a','^[a-z&&[a-c]-[b]]$'), \
                 regexp_like('b','^[a-z&&[a-c]-[b]]$'), regexp_like('x','^[a-z&&[a-c]-[b]]$'), \
                 regexp_like('a','^[[a-c]--[b]-[a]]$'), regexp_like('b','^[[a-c]--[b]-[a]]$'), \
                 regexp_like('c','^[[a-c]--[b]-[a]]$'), regexp_like('b','^[a-c--[b]&[c]]$'), \
                 regexp_like('c','^[a-c--[b]&[c]]$'), regexp_like('a','^[[a-c]-[b]a&&b]$'), \
                 regexp_like('b','^[[a-c]-[b]a&&b]$'), regexp_like('a','^[^[a-c]-[b]]$'), \
                 regexp_like('b','^[^[a-c]-[b]]$'))",
                Ok("100101110001"),
            ),
            (
                "SELECT concat(regexp_like('a','^[A[b]-[a]]$'), regexp_like('A','^[A[b]-[a]]$'), \
                 regexp_like('a','^[A[b]&[a]]$'), regexp_like('A','^[A[b]&[a]]$'), \
                 regexp_like('a','^[A[b]&[a]]$','c'), regexp_like('A','^[A[b]&[a]]$','c'))",
                Ok("001100"),
            ),
            (
                "SELECT concat(regexp_like('a','^[[a-c]-[b]-]$'), regexp_like('-','^[[a-c]-[b]-]$'), \
                 regexp_like('b','^[[a-c]&[b]&]$'), regexp_like('&','^[[a-c]&[b]&]$'), \
                 regexp_like('c','^[[a-c]-[b]-c]$'), regexp_like('-','^[[a-c]-[b]-c]$'), \
                 regexp_like('a','^[[a-c]-[b]x-[a]]$'), regexp_like('-','^[[a-c]-[b]x-[a]]$'), \
                 regexp_like('a','^[[a]-&[a]]$'), regexp_like('&','^[[a]-&[a]]$'), \
                 regexp_like('-','^[[a]-&[a]]$'), regexp_like('a','^[[a-c]-[b]&-d]$'), \
                 regexp_like('b','^[[a-c]-[b]&-d]$'), regexp_like('c','^[[a-c]-[b]&-d]$'))",
                Ok("10101011111101"),
            ),
        ],
    );
}

/// The `-` after a `&` ranges from the last character a bracket expression
/// of the pattern named, and an escaped character can start or end a range.
#[test]
fn mysql_regexp_range_after_an_ampersand_or_escape() {
    check(
        "regexp_set_ranges",
        &[
            (
                "SELECT concat(regexp_like('a','^[a&-z]$'), regexp_like('b','^[a&-z]$'), \
                 regexp_like('&','^[a&-z]$'), regexp_like('-','^[a&-z]$'), regexp_like('a','^[x&-z]$'), \
                 regexp_like('x','^[x&-z]$'), regexp_like('z','^[x&-z]$'), regexp_like('&','^[x&-z]$'), \
                 regexp_like('a','^[a&x&-z]$'), regexp_like('b','^[a&x&-z]$'), \
                 regexp_like('x','^[a&x&-z]$'), regexp_like('a','^[a-e&-c]$'), \
                 regexp_like('c','^[a-e&-c]$'), regexp_like('&','^[a-e&-c]$'), \
                 regexp_like('a','^[[a]&-z]$'), regexp_like('b','^[[a]&-z]$'), \
                 regexp_like('z','^[[a]&-z]$'), regexp_like('-','^[[a]&-z]$'), \
                 regexp_like('a','^[a&-]$'), regexp_like('&','^[a&-]$'), regexp_like('-','^[a&-]$'), \
                 regexp_like('b','^[a&-[b]]$'), regexp_like('&','^[a&-[b]]$'), \
                 regexp_like('-','^[a&-[b]]$'))",
                Ok("111001111011111110111111"),
            ),
            (
                "SELECT concat(regexp_like('a','^[\\\\n-z]$'), regexp_like('1','^[\\\\n-z]$'), \
                 regexp_like(',','^[,-\\\\-]$'), regexp_like('-','^[,-\\\\-]$'), \
                 regexp_like('&','^[,-\\\\-]$'), regexp_like('b','^[a-c\\\\-z]$'), \
                 regexp_like('-','^[a-c\\\\-z]$'), regexp_like('z','^[a-c\\\\-z]$'))",
                Ok("11110111"),
            ),
            (
                "SELECT concat(regexp_like('b&','[b][&-d]'), regexp_like('bb','[b][&-d]'), \
                 regexp_like('bc','[b][&-d]'), regexp_like('b','[b][&-d]'))",
                Ok("1110"),
            ),
            ("SELECT regexp_like('a','b[&-d]')", reversed()),
            ("SELECT regexp_like('a','^[a-&&b]$')", reversed()),
            ("SELECT regexp_like('a','[z-a]')", reversed()),
            ("SELECT regexp_like('a','^[+-\\\\d]$')", syntax(6)),
            (
                "SELECT regexp_like('a','^[[:]a:]$')",
                error(3685, "Illegal argument to a regular expression."),
            ),
        ],
    );
}

/// An operator with no members on one side is a syntax error, placed at
/// its second sign when nothing comes before it and at the `]` when
/// nothing comes after.
#[test]
fn mysql_regexp_set_operator_without_operand_is_a_syntax_error() {
    check(
        "regexp_set_operator_errors",
        &[
            ("SELECT regexp_like('a','^[&&a]$')", syntax(4)),
            ("SELECT regexp_like('a','^[--a]$')", syntax(4)),
            ("SELECT regexp_like('a','^[^&&a]$')", syntax(5)),
            ("SELECT regexp_like('a','^[a&&]$')", syntax(6)),
            ("SELECT regexp_like('a','^[a--]$')", syntax(6)),
            ("SELECT regexp_like('a','^[a-z--]$')", syntax(8)),
            ("SELECT regexp_like('a','^[[a]&&]$')", syntax(8)),
            ("SELECT regexp_like(']','^[]&&]]$')", syntax(6)),
        ],
    );
}

/// Groups and bracket expressions nested 100 deep together are refused,
/// before an unclosed one is noticed.
#[test]
fn mysql_regexp_nesting_100_deep_is_refused() {
    check(
        "regexp_nesting_depth",
        &[
            ("SELECT regexp_like('a', repeat('[',200000))", too_deep()),
            (
                "SELECT concat(regexp_like('a', concat(repeat('[',99),'a',repeat(']',99))))",
                Ok("1"),
            ),
            (
                "SELECT regexp_like('a', concat(repeat('[',100),'a',repeat(']',100)))",
                too_deep(),
            ),
            (
                "SELECT concat(regexp_like('a', concat(repeat('(',99),'a',repeat(')',99))))",
                Ok("1"),
            ),
            (
                "SELECT regexp_like('a', concat(repeat('(',100),'a',repeat(')',100)))",
                too_deep(),
            ),
            (
                "SELECT concat(regexp_like('a', concat(repeat('(',50),repeat('[',49),'a',repeat(']',49),repeat(')',50))))",
                Ok("1"),
            ),
            (
                "SELECT regexp_like('a', concat(repeat('(',50),repeat('[',50),'a',repeat(']',50),repeat(')',50)))",
                too_deep(),
            ),
            ("SELECT regexp_like('a', repeat('[',99))", unclosed()),
            (
                "SELECT regexp_like('a', concat(repeat('(',99),'a'))",
                unbalanced(),
            ),
            (
                "SELECT regexp_like('a', concat(repeat('(',100),'a'))",
                too_deep(),
            ),
        ],
    );
}
