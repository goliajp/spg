//! 9.2.0 — the Greek small letters with a subscript iota have a one-letter
//! capital: under a libc collation and `pg_c_utf8` PostgreSQL 18.6 answers
//! `upper('ᾳ')` with `ᾼ`, and the regex `i` flag lets a pattern `ᾳ` match
//! `ᾼ`. SPG kept `ᾳ` unchanged, because the letter's full uppercase is two
//! letters (`ΑΙ`). Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_collations_920::start_locale;
use crate::e2e_copy_903::rows;
use crate::e2e_table_locks_920::{connect, unique_dir};

#[test]
fn letters_with_a_subscript_iota_have_a_one_letter_capital() {
    let dir = unique_dir();
    // measured in an en_US.utf8 database, where an uncollated value maps
    // every letter; one created under C maps ASCII letters alone
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    let _child = common::ChildGuard(child);
    for (sql, want) in [
        (
            "SELECT upper('ᾳ ᾀ ᾇ ᾐ ᾗ ᾠ ᾧ ῃ ῳ' collate \"en_US\"), \
             upper('ᾼ ᾈ ᾏ ῌ ῼ' collate \"en_US\")",
            "ᾼ ᾈ ᾏ ᾘ ᾟ ᾨ ᾯ ῌ ῼ|ᾼ ᾈ ᾏ ῌ ῼ",
        ),
        (
            "SELECT lower('ᾼ ᾈ ᾏ ῌ ῼ' collate \"en_US\"), initcap('xᾳy ᾳy ῳb' collate \"en_US\")",
            "ᾳ ᾀ ᾇ ῃ ῳ|Xᾳy ᾼy ῼb",
        ),
        (
            "SELECT upper('ᾳ ῃ' collate pg_c_utf8), initcap('ᾳb' collate pg_c_utf8), \
             upper('ﬁ ß ŉ ΐ' collate \"en_US\"), upper('ǅ' collate \"en_US\")",
            "ᾼ ῌ|ᾼb|ﬁ ß ŉ ΐ|Ǆ",
        ),
        (
            "SELECT regexp_like('ᾼ', 'ᾳ', 'i'), 'ᾼ' ~* 'ᾳ', 'ῼ' ~* 'ῳ', 'ᾈ' ~* 'ᾀ', \
             'ᾳ' ~* 'ᾼ', 'ᾼ' ~* 'ᾳ' collate \"en-x-icu\"",
            "t|t|t|t|t|t",
        ),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
