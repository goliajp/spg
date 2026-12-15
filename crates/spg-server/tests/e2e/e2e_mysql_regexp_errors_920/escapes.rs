//! Escape sequences and class names inside a bracket expression of MySQL's
//! regexp functions, as MySQL 9.7.4 answers them over the text protocol
//! and prepared.

use std::time::{Duration, Instant};

use super::nested_set::{Answer, answer, error, likes, reversed, unclosed};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, spawn};

fn bad_escape() -> Answer {
    error(3689, "Unrecognized escape sequence in regular expression.")
}

fn illegal() -> Answer {
    error(3685, "Illegal argument to a regular expression.")
}

/// `\x`, `\u`, `\U` and `\0` name a character by its number, alone and at
/// either end of a range; two that make a surrogate pair are one character.
#[test]
fn mysql_regexp_numbered_characters_in_brackets() {
    let some: &[&str] = &["a", "b", "c", "A", "1", "中", "😀", "-"];
    let more: &[&str] = &["a", "A", "b", "B", "c"];
    let others: &[&str] = &["a", "-", "]", "[", "&", "\u{FFFD}", "\u{E000}"];
    likes(
        "regexp_set_numbers",
        &[
            ("^[\\u4e2d]$", "c", some, Ok("00000100")),
            ("^[\\u4e00-\\u9fa5]$", "c", some, Ok("00000100")),
            ("^[\\u0061]$", "c", some, Ok("10000000")),
            ("^[\\u0061-\\u0063]$", "c", some, Ok("11100000")),
            ("^[a-\\u0062]$", "c", some, Ok("11000000")),
            ("^[\\x61]$", "c", some, Ok("10000000")),
            ("^[\\x61-\\x62]$", "c", some, Ok("11000000")),
            ("^[\\x{61}-\\x{63}]$", "c", some, Ok("11100000")),
            ("^[\\x{4e2d}]$", "c", some, Ok("00000100")),
            ("^[\\x{1f600}]$", "c", some, Ok("00000010")),
            ("^[\\x{0000061}]$", "c", some, Ok("10000000")),
            ("^[\\U0001F600]$", "c", some, Ok("00000010")),
            ("^[\\0101]$", "c", some, Ok("00010000")),
            ("^[\\061]$", "c", some, Ok("00001000")),
            ("^[\\x620]$", "c", some, Ok("01000000")),
            ("^[\\x{62}&&\\x{61}-\\x{63}]$", "c", some, Ok("01000000")),
            ("^[\\x61--\\x61]$", "c", some, Ok("00000000")),
            ("^[a&-\\x63]$", "c", some, Ok("11100000")),
            ("^[\\ud83d\\ude00]$", "c", some, Ok("00000010")),
            ("^[\\ud83d]$", "c", some, Ok("00000000")),
            ("^[\\u0061]$", "", more, Ok("11000")),
            ("^[\\x61-\\x62]$", "", more, Ok("11110")),
            ("^[\\x{61}-c]$", "", more, Ok("11111")),
            ("^[\\x5da]$", "c", others, Ok("1010000")),
            ("^[a\\x2dz]$", "c", others, Ok("1100000")),
            ("^[\\x26\\x26a]$", "c", others, Ok("1000100")),
            ("^[\\x61-]$", "c", others, Ok("1100000")),
            ("^[[a-c]-[\\x62]]$", "c", others, Ok("1000000")),
            ("^[[\\x61-\\x63]&[\\x62]]$", "c", others, Ok("0000000")),
            ("^[a-\\ud83d]$", "c", others, Ok("1000000")),
            ("^[\\ud83d-\\uffff]$", "c", others, Ok("0000011")),
            ("^[\\ud83d--a]$", "c", others, Ok("0000000")),
            ("^[^\\ud83d]$", "c", others, Ok("1111111")),
            ("^[^\\x61]$", "c", others, Ok("0111111")),
            ("^[\\u61]$", "c", &["a"], bad_escape()),
            ("^[\\u]$", "c", &["a"], bad_escape()),
            ("^[\\uzzzz]$", "c", &["a"], bad_escape()),
            ("^[\\x]$", "c", &["a"], bad_escape()),
            ("^[\\xz]$", "c", &["a"], bad_escape()),
            ("^[\\x{110000}]$", "c", &["a"], bad_escape()),
            ("^[\\x{}]$", "c", &["a"], bad_escape()),
            ("^[\\x{61]$", "c", &["a"], bad_escape()),
            ("^[\\x{zz}]$", "c", &["a"], bad_escape()),
            ("^[\\x{00000061}]$", "c", &["a"], bad_escape()),
            ("^[\\U00110000]$", "c", &["a"], bad_escape()),
            ("^[\\U61]$", "c", &["a"], bad_escape()),
            ("^[\\0]$", "c", &["a"], bad_escape()),
            ("^[\\08]$", "c", &["a"], bad_escape()),
            ("^[a-\\u]$", "c", &["a"], bad_escape()),
            ("^[z-\\u0061]$", "c", &["a"], reversed()),
            ("^[a-\\x5d]$", "c", &["a"], reversed()),
        ],
    );
}

/// `\a`, `\e` and `\cX` name a control character, `\v` the vertical spaces,
/// and `\b` is `b`; as the end of a range `\v` is `v`.
#[test]
fn mysql_regexp_letter_escapes_in_brackets() {
    let some: &[&str] = &[
        "\u{7}", "\u{1}", "\u{1A}", "\u{1B}", "a", "b", "B", "c", "-",
    ];
    let more: &[&str] = &[
        "\u{7}", "\u{1}", "\u{1A}", "\u{1B}", "a", "b", "B", "c", "-", "\t",
    ];
    let others: &[&str] = &[
        "a", "\u{1C}", "\u{1D}", "\t", "\u{B}", "\u{2028}", "v", "x", "]", "1",
    ];
    likes(
        "regexp_set_letters",
        &[
            ("^[\\a]$", "c", some, Ok("100000000")),
            ("^[\\a-\\r]$", "c", some, Ok("100000000")),
            ("^[\\e]$", "c", some, Ok("000100000")),
            ("^[\\ca]$", "c", some, Ok("010000000")),
            ("^[\\cA]$", "c", some, Ok("010000000")),
            ("^[\\cA-\\cZ]$", "c", some, Ok("111000000")),
            ("^[\\cA-\\cB-]$", "c", some, Ok("010000001")),
            ("^[\\b]$", "c", more, Ok("0000010000")),
            ("^[\\c[]$", "c", some, Ok("000100000")),
            ("^[\\c]]$", "c", others, Ok("0010000000")),
            ("^[\\cé]$", "c", others, Ok("0001000000")),
            ("^[\\c\\x]$", "c", others, Ok("0100000100")),
            ("^[\\c-a]$", "c", others, Ok("1000000000")),
            ("^[\\v]$", "c", others, Ok("0000110000")),
            ("^[\\v-a]$", "c", others, Ok("1000110000")),
            ("^[a-\\v]$", "c", others, Ok("1000001000")),
            ("^[\\1-\\3]$", "c", others, Ok("0000000001")),
            ("^[\\c]$", "c", &["a"], unclosed()),
            ("^[\\c\\\\]$", "c", &["a"], unclosed()),
        ],
    );
}

/// `[:^name:]` is every other character, case, spaces, `-` and `_` do not
/// tell names apart.
#[test]
fn mysql_regexp_complement_of_a_named_class() {
    let some: &[&str] = &["a", "A", "1", "_", " ", "!", "\u{7F}"];
    let more: &[&str] = &["a", "A", "1"];
    likes(
        "regexp_set_class_names",
        &[
            ("^[[:^alpha:]]$", "c", some, Ok("0011111")),
            ("^[[:^digit:]]$", "c", some, Ok("1101111")),
            ("^[[:^lower:]]$", "c", some, Ok("0111111")),
            ("^[[:^upper:]]$", "c", some, Ok("1011111")),
            ("^[[:^space:]]$", "c", some, Ok("1111011")),
            ("^[^[:^alpha:]]$", "c", some, Ok("1100000")),
            ("^[[:^alpha:]a]$", "c", some, Ok("1011111")),
            ("^[[:^alpha:]&&[:digit:]]$", "c", some, Ok("0010000")),
            ("^[[:alnum:]--[:^digit:]]$", "c", some, Ok("0010000")),
            ("^[[:^alpha:]-[!]]$", "c", some, Ok("0011101")),
            ("^[[a1]&[:^alpha:]]$", "c", some, Ok("0010000")),
            ("^[[:ALPHA:]]$", "c", some, Ok("1100000")),
            ("^[[:al-pha:]]$", "c", some, Ok("1100000")),
            ("^[[:^AlPhA:]]$", "c", some, Ok("0011111")),
            ("^[[:^:]]$", "c", some, Ok("0000000")),
            ("^[[:^alpha]]$", "c", some, Ok("1000000")),
            ("^[[:^lower:]]$", "", more, Ok("001")),
            ("^[[:^upper:]]$", "", more, Ok("001")),
            ("^[[:^^alpha:]]$", "c", &["a"], illegal()),
            ("^[[:^nope:]]$", "c", &["a"], illegal()),
            ("^[[: ^alpha:]]$", "c", &["a"], illegal()),
            ("^[[:alphas:]]$", "c", &["a"], illegal()),
        ],
    );
}

/// Folding reads each nested set once, however deep it stands.
#[test]
fn mysql_regexp_deeply_nested_sets_compile_in_time() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_set_cost");
    let sql = "SELECT concat(regexp_like('a', concat(repeat('[',98), repeat('\\\\W',500), \
               repeat('&&[^x]]',98)), 'i'))";
    let started = Instant::now();
    assert_eq!(answer(&mut s, sql), Ok("0".to_string()));
    let took = started.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
}
