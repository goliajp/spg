//! The options a pattern of MySQL's regexp functions sets for itself, as
//! MySQL 9.7.4 answers them over the text protocol and prepared.

use super::nested_set::{Answer, answer, error, likes, syntax_at as syntax, unbalanced, unclosed};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

fn bad_option() -> Answer {
    error(3900, "Invalid match mode flag in regular expression.")
}

/// `(?i)` in a match that minds the case folds as the match type `i` does,
/// and `(?-i)` undoes that match type.
#[test]
fn mysql_regexp_ignore_case_option_folds_named_classes_and_sets() {
    let some: &[&str] = &["a", "A", "b", "B", "x", "X", "1"];
    let more: &[&str] = &["a", "A", "b", "B", "x", "X", "1", "é", "É", "s", "ſ"];
    let others: &[&str] = &["a", "A", "b", "B", "x", "X", "1", "é", "É"];
    likes(
        "regexp_option_sets",
        &[
            ("(?i)^[[:lower:]]$", "c", some, Ok("1111110")),
            ("(?i)^[^[:lower:]]$", "c", some, Ok("0000001")),
            ("(?i)^[[:upper:]]$", "c", some, Ok("1111110")),
            ("(?i)^[[a]]$", "c", more, Ok("11000000000")),
            ("(?i)^[[^ab]x]$", "c", more, Ok("00001111111")),
            ("(?i)^[^[^ab]]$", "c", more, Ok("11110000000")),
            ("(?i)^[A--a]$", "c", more, Ok("11000000000")),
            ("(?i)^[A--[a]]$", "c", more, Ok("00000000000")),
            ("(?i)^[A&&[a]]$", "c", more, Ok("11000000000")),
            ("(?i)^[[k]s]$", "c", more, Ok("00000000011")),
            ("(?i)^[[a-c]-[b]]$", "c", more, Ok("11000000000")),
            ("(?-i)^[[:lower:]]$", "i", some, Ok("1010100")),
            ("(?-i)^[^[:lower:]]$", "i", some, Ok("0101011")),
            ("(?-i)^[[a]]$", "i", others, Ok("100000000")),
            ("(?-i)^[[^ab]x]$", "i", others, Ok("010111111")),
            ("(?-i)^[A--a]$", "i", others, Ok("010000000")),
            ("(?-i)^\\x61$", "i", others, Ok("100000000")),
        ],
    );
}

/// The same over a column whose collation minds the case.
#[test]
fn mysql_regexp_ignore_case_option_on_a_binary_collation() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_option_bin");
    exec_ok(
        &mut s,
        "CREATE TABLE t (c varchar(9) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin, d varchar(9))",
    );
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES ('a','a'),('A','A'),('b','b'),('B','B'),('1','1'),('x','x'),('X','X')",
    );
    for (call, want) in [
        ("c REGEXP '(?i)^[[:lower:]]$'", "0,1,1,1,1,1,1"),
        ("c REGEXP '(?i)^[^[:lower:]]$'", "1,0,0,0,0,0,0"),
        ("regexp_like(c,'(?i)^[[a]]$')", "0,1,0,0,1,0,0"),
        ("regexp_instr(c,'(?i)^[[^ab]x]$')", "1,0,0,1,0,0,1"),
        ("regexp_replace(c,'(?i)^[[a-c]-[b]]$','#')", "1,#,B,X,#,b,x"),
        ("d REGEXP '^(?-i)[[a]]$'", "0,0,0,0,1,0,0"),
        ("d REGEXP '^(?-i)[[:lower:]]$'", "0,0,0,0,1,1,1"),
    ] {
        let sql = format!("SELECT group_concat({call} ORDER BY c) FROM t");
        assert_eq!(answer(&mut s, &sql), Ok(want.to_string()), "{sql}");
    }
}

/// An option group holds from where it stands to the end of the group
/// around it, through the branches that follow; `(?i:…)` holds inside.
#[test]
fn mysql_regexp_options_hold_to_the_end_of_their_group() {
    let some: &[&str] = &["ab", "Ab", "aB", "AB", "A", "B", "C"];
    let more: &[&str] = &["abc", "aBc", "aBC", "ABC", "Abc"];
    let others: &[&str] = &["aa", "aA", "Aa", "AA"];
    likes(
        "regexp_option_scope",
        &[
            ("^a(?i)b$", "c", some, Ok("1010000")),
            ("^a(?i)[[b]]$", "c", some, Ok("1010000")),
            ("^(?i)a(?-i)b$", "c", some, Ok("1100000")),
            ("^(?i:a)b$", "c", some, Ok("1100000")),
            ("^(?:(?i)a)b$", "c", some, Ok("1100000")),
            ("^a(?i)(?-i)b$", "c", some, Ok("1000000")),
            ("^(?i-i)ab$", "c", some, Ok("1000000")),
            ("^(?-)ab$", "c", some, Ok("1000000")),
            ("^(?i--s)ab$", "c", some, Ok("1111000")),
            ("^(?:a(?i)b|c)$", "c", some, Ok("1010001")),
            ("^(?:a|b(?i)|c)$", "c", some, Ok("0000001")),
            ("a|(?i)b|c", "c", some, Ok("1111011")),
            ("^a(?i:[[:lower:]])c$", "c", more, Ok("11000")),
            ("^(a(?i)b)c$", "c", more, Ok("11000")),
            ("^(?i)a(?-i:b)c$", "c", more, Ok("10001")),
            ("^(?i)(?:a(?-i)b)c$", "c", more, Ok("10001")),
            ("^(?i)a(?-i)b$", "i", some, Ok("1100000")),
            ("^(?-)ab$", "i", some, Ok("1111000")),
            ("^(?=(?i)a)Ab$", "i", some, Ok("1111000")),
            ("^(a)(?-i)\\1$", "", others, Ok("1001")),
            ("^(?-i)(a)(?i)\\1$", "", others, Ok("1100")),
        ],
    );
}

/// `ss` matches `ß` only as two letters side by side: a group or an option
/// between them, or a quantifier on one, keeps them apart.
#[test]
fn mysql_regexp_letters_folding_to_one_character_stand_in_one_run() {
    let some: &[&str] = &["ss", "ß", "SS", "ſs"];
    likes(
        "regexp_option_runs",
        &[
            ("^(?i)ss$", "c", some, Ok("1111")),
            ("^(?i:ss)$", "c", some, Ok("1111")),
            ("^(?i)s(?#x)s$", "c", some, Ok("1111")),
            ("^(?i)(?:ss)+$", "c", some, Ok("1111")),
            ("^(?i)(?:s)s$", "c", some, Ok("1011")),
            ("^(?i)s(?:s)$", "c", some, Ok("1011")),
            ("^(?i)(s)s$", "c", some, Ok("1011")),
            ("^(?i)s(?i)s$", "c", some, Ok("1011")),
            ("^(?i:s)(?i:s)$", "c", some, Ok("1011")),
            ("^(?i)ss+$", "c", some, Ok("1011")),
            ("^(?i)ß$", "c", some, Ok("1111")),
            ("^(?-i:ß)$", "c", some, Ok("0100")),
        ],
    );
}

/// `(?s)`, `(?m)` and `(?d)`, which the match types `n`, `m` and `u` name.
#[test]
fn mysql_regexp_dot_and_line_options() {
    let some: &[&str] = &["\n", "\na", "a\nb", "a\u{85}"];
    let more: &[&str] = &["\n", "a\nb"];
    let others: &[&str] = &["\r", "a\u{85}"];
    likes(
        "regexp_option_lines",
        &[
            ("^(?s).$", "c", some, Ok("1001")),
            ("^(?s:.)$", "c", some, Ok("1001")),
            ("(?m)^a$", "c", some, Ok("0111")),
            ("(?m)^b$", "c", some, Ok("0010")),
            ("a(?m)$", "c", some, Ok("0111")),
            ("(?d)^.$", "c", some, Ok("0000")),
            ("(?d)^a$", "c", some, Ok("0000")),
            ("(?md)a$", "c", some, Ok("0110")),
            ("^.(?s).b$", "c", some, Ok("0010")),
            ("^(?-s).$", "n", more, Ok("00")),
            ("^.(?s).b$", "n", more, Ok("01")),
            ("(?-d)^.$", "u", others, Ok("01")),
        ],
    );
}

/// Under `(?x)` white space and comments count for nothing, between the
/// signs of an operator and inside nested sets too, and a syntax error is
/// placed in the pattern as written.
#[test]
fn mysql_regexp_expanded_option_reaches_into_sets() {
    let some: &[&str] = &["a", "b", " ", "#", "x"];
    let more: &[&str] = &["ab", "a b"];
    let others: &[&str] = &["ab", "a b", "ac"];
    let spaced: &[&str] = &["ab", "a b", "ac", "a ", " a"];
    likes(
        "regexp_option_expanded",
        &[
            ("(?x)^[ a b ]$", "c", some, Ok("11000")),
            ("(?x)^[[a] [b]]$", "c", some, Ok("11000")),
            ("(?x)^ [[ab] x] $", "c", some, Ok("11001")),
            ("(?x)^[[^a b]x]$", "c", some, Ok("00111")),
            ("(?x)^[a-z && [ab]]$", "c", some, Ok("11000")),
            ("(?x)^[a - c]$", "c", some, Ok("11000")),
            ("(?x)^[a& &b]$", "c", some, Ok("00000")),
            ("(?x)^[ ^a]$", "c", some, Ok("01111")),
            ("(?x)^[\\ ]$", "c", some, Ok("00100")),
            ("(?x)^[a#]\n]$", "c", some, Ok("10000")),
            ("(?x)^[ ]$", "c", &["a"], unclosed()),
            ("(?x)^[[a]#b]$", "c", &["a"], unclosed()),
            ("(?x)^[a [: alpha :]]$", "c", some, Ok("11001")),
            ("^a(?x) b$", "c", more, Ok("10")),
            ("^(?x: a )b$", "c", more, Ok("10")),
            ("(?x)^a(?-x) b$", "c", more, Ok("01")),
            ("^(?x:[a b])[a b]$", "c", spaced, Ok("10010")),
            ("^((?x)[a b])[a b]$", "c", spaced, Ok("10010")),
            ("(?x)^(?-x:[a b])[a b]$", "c", spaced, Ok("10001")),
            ("(?x)^a (?# ( [ ) b$", "c", others, Ok("100")),
            ("(?x)^a(?#b)c$", "c", others, Ok("001")),
            ("(?x)^a # (?i)\nb$", "c", others, Ok("100")),
            ("(?x) a\n\n  [a -- ]", "c", &["a"], syntax(3, 9)),
            ("(?x) a ( * )", "c", &["a"], syntax(1, 10)),
            ("(?x)[a -\\d]", "c", &["a"], syntax(1, 10)),
        ],
    );
}

/// A letter that opens no option is a syntax error, one after another
/// letter an error of its own, and an option group takes no quantifier.
#[test]
fn mysql_regexp_option_errors() {
    likes(
        "regexp_option_errors",
        &[
            ("a(?j)", "c", &["a"], syntax(1, 4)),
            ("(?)", "c", &["a"], syntax(1, 3)),
            ("(? i)a", "c", &["a"], syntax(1, 3)),
            ("(?ij)a", "c", &["a"], bad_option()),
            ("(?i", "c", &["a"], bad_option()),
            ("(?-j)a", "c", &["a"], bad_option()),
            ("(?i|a)", "c", &["a"], bad_option()),
            ("(?i:a", "c", &["a"], unbalanced()),
            ("(?i)?a", "c", &["a"], syntax(1, 5)),
            ("a(?i){2}", "c", &["a"], syntax(1, 6)),
            ("(?i)a**", "c", &["a"], syntax(1, 7)),
            ("(?i)[a--]", "c", &["a"], syntax(1, 9)),
            ("***=a", "c", &["a"], syntax(1, 1)),
            ("(?", "c", &["a"], syntax(1, 2)),
            ("^(?b)ab$", "c", &["a"], syntax(1, 4)),
            ("^(?q)ab$", "c", &["a"], syntax(1, 4)),
        ],
    );
}
