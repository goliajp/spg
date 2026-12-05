//! 9.2.0 — case-insensitive regex matching (`~*`, the `i` flag, `(?i)`)
//! folds every letter, not only ASCII ones. `regexp_match('ÄB', 'ä', 'i')`
//! is `{Ä}` on PostgreSQL 18.6 in a UTF8 database; SPG answered NULL. PG
//! adds each pattern character's own upper- and lower-case form, one
//! character for one, so the pattern side decides: `ς` matches `Σ` but `Σ`
//! does not match `ς`, and `ß` gains nothing. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_collations_920::start_locale;
use crate::e2e_copy_903::rows;
use crate::e2e_table_locks_920::{connect, unique_dir};

#[test]
fn case_insensitive_regex_matching_folds_every_letter() {
    let dir = unique_dir();
    // measured in an en_US.utf8 database, where an uncollated value maps
    // every letter; one created under C maps ASCII letters alone
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    let _child = common::ChildGuard(child);
    for (sql, want) in [
        ("SELECT regexp_match('ÄB', 'ä', 'i')", "{Ä}"),
        ("SELECT regexp_match('äb', 'ÄB', 'i')", "{äb}"),
        ("SELECT 'ÄB' ~* 'äb', 'äb' ~* 'ÄB', 'ÄB' !~* 'äb'", "t|t|f"),
        (
            "SELECT 'école' ~* '^ÉCOLE$', 'Ж' ~* 'ж', '𐐀' ~* '𐐨'",
            "t|t|t",
        ),
        (
            "SELECT regexp_match('ΣΑΣ', 'σας', 'i'), regexp_match('σας', 'ΣΑΣ', 'i') IS NULL",
            "{ΣΑΣ}|t",
        ),
        (
            "SELECT regexp_like('ς', 'Σ', 'i'), regexp_like('σ', 'ς', 'i'), \
             regexp_like('Σ', 'ς', 'i')",
            "f|f|t",
        ),
        (
            "SELECT regexp_like('ß', 'ẞ', 'i'), regexp_like('ẞ', 'ß', 'i'), \
             regexp_like('STRASSE', 'straße', 'i')",
            "t|f|f",
        ),
        (
            "SELECT regexp_like('ǅ', 'ǆ', 'i'), regexp_like('Ǆ', 'ǅ', 'i'), \
             regexp_like('ǆ', 'Ǆ', 'i')",
            "f|t|t",
        ),
        (
            "SELECT regexp_like('İ', 'i', 'i'), regexp_like('ı', 'I', 'i'), \
             regexp_like('i', 'İ', 'i'), regexp_like('I', 'ı', 'i')",
            "f|f|t|t",
        ),
        (
            "SELECT regexp_like(E'\\u212A', 'k', 'i'), regexp_like('k', E'\\u212A', 'i'), \
             regexp_like('K', E'\\u212A', 'i'), regexp_like('µ', 'Μ', 'i'), \
             regexp_like('Μ', 'µ', 'i')",
            "f|t|f|f|t",
        ),
        (
            "SELECT regexp_like('Ä', '[ä]', 'i'), regexp_like('Ö', '[à-ä]', 'i'), \
             regexp_like('Â', '[à-ä]', 'i'), regexp_like('â', '[À-Ä]', 'i'), \
             regexp_like('Я', '[а-я]', 'i'), regexp_like('ä', '[A-Z]', 'i')",
            "t|f|t|t|t|f",
        ),
        (
            "SELECT regexp_like('ä', '[^Ä]', 'i'), regexp_like('Ä', '[^ä-ö]', 'i'), \
             regexp_like('x', '[^ä]', 'i')",
            "f|f|t",
        ),
        (
            "SELECT regexp_match('ÄÖ', '(ä)\\1', 'i') IS NULL, regexp_match('äÄ', '(ä)\\1', 'i')",
            "t|{ä}",
        ),
        ("SELECT regexp_replace('ÄäÖ', 'ä', 'x', 'gi')", "xxÖ"),
        (
            "SELECT regexp_replace('Ärger ärger', '(ä)rger', '<\\1>', 'gi')",
            "<Ä> <ä>",
        ),
        ("SELECT regexp_count('ÄäÖö', '[äö]', 1, 'i')", "4"),
        ("SELECT regexp_split_to_array('aÄbäc', 'ä', 'i')", "{a,b,c}"),
        ("SELECT substring('xÄy' from '(?i)ä')", "Ä"),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
