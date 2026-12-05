//! The rules a collator runs under, which depend on the provider the
//! collation comes from.
//!
//! PostgreSQL's libc collations (`en_US.utf8`) are glibc's: punctuation
//! and spaces are ignored until a fourth level. Its ICU collations
//! (`en-US-x-icu`, `und-x-icu`, `unicode`, and whatever `CREATE COLLATION
//! ... (provider = icu)` makes) run ICU with its default attributes, where
//! punctuation carries a primary weight and sorts before digits and
//! letters: PG 18.6 orders `_x, a, b, B, c` under `en-US-x-icu` and
//! `a, b, B, c, _x` under `en_US`.

use alloc::vec::Vec;
use core::cmp::Ordering;

use icu_collator::options::{AlternateHandling, CollatorOptions, MaxVariable};

/// Whether `name` (as performed) is one of PostgreSQL's ICU collations.
pub(super) fn is_icu_name(name: &str) -> bool {
    let head = name.split(['.', '@']).next().unwrap_or(name).trim();
    head.eq_ignore_ascii_case("unicode")
        || head
            .len()
            .checked_sub(6)
            .and_then(|at| head.get(at..))
            .is_some_and(|tail| tail.eq_ignore_ascii_case("-x-icu"))
}

/// The options a collator for `name` runs under. An ICU collation has
/// no fourth level: two values ICU calls equal are ordered by their bytes.
pub(super) fn options_for(name: &str) -> CollatorOptions {
    if is_icu_name(name) {
        CollatorOptions::default()
    } else {
        libc_options()
    }
}

/// 9.0.2 — the level that decides between two values a libc collation
/// calls equal, before their bytes do.
///
/// PostgreSQL's `en_US.utf8` is glibc's, where punctuation and spaces are
/// ignored at the first three levels and ordered at a fourth by where they
/// stand. ICU with [`libc_options`] agrees on the first three and has no
/// fourth, so the BYTES decided, and `_` (0x5F) sits between the capital
/// letters and the small ones. sentori measured the result on every build
/// from 7.38.6 to 9.0.1, against PostgreSQL 18.6:
///
/// ```text
///   '_Z' < 'Z'     PG t   SPG f          '_z' < 'z'   both t (by luck)
///   '_A' < 'A'     PG t   SPG f          '-Z' < 'Z'   both t
///   'A_B' < 'AB'   PG t   SPG f          'A B' < 'AB' both t
///   ORDER BY over _Y,Y,_Z,Z    PG _Y,Y,_Z,Z    SPG Y,_Y,Z,_Z
/// ```
///
/// The rule that reproduces every row above: walk both strings, a
/// punctuation or space character standing for its own bytes and any
/// other character for a weight above all of them, and compare those.
/// Two strings of punctuation alone still order by their bytes, which is
/// PostgreSQL's answer for that shape (measured, round 690).
pub(super) fn variable_tiebreak(a: &str, b: &str) -> Ordering {
    variable_tiebreak_key(a).cmp(&variable_tiebreak_key(b))
}

/// The bytes [`variable_tiebreak`] compares: never a zero byte, so a sort
/// key can carry it between NUL separators.
pub(super) fn variable_tiebreak_key(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    write_variable_tiebreak(s, |b| out.extend_from_slice(b));
    out
}

/// The bytes of [`variable_tiebreak_key`], handed to `put` a piece at a
/// time, so a key can be built without a buffer of its own.
pub(super) fn write_variable_tiebreak(s: &str, mut put: impl FnMut(&[u8])) {
    let mut buf = [0u8; 4];
    for ch in s.chars() {
        if is_variable_weight(ch) {
            put(ch.encode_utf8(&mut buf).as_bytes());
        } else if !is_combining_mark(ch) {
            put(&[0xFF]);
        }
        // A combining mark is part of the letter before it, not a place
        // of its own: `e` + U+0301 and U+00E9 are one letter each, and
        // counting the mark made the decomposed form LONGER here, where
        // PostgreSQL leaves the tie to the bytes (decomposed first).
    }
}

/// The combining-mark blocks: marks that attach to the character before.
fn is_combining_mark(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
    )
}

/// A character ICU treats as variable under `MaxVariable::Symbol`, and
/// glibc ignores at the first three levels: white space, punctuation and
/// symbols (`+ < = > ^ | ~` among them), not letters, digits or currency
/// signs (measured on PostgreSQL 18.6: `$ £ ¥ €` carry a primary weight).
pub(super) fn is_variable_weight(ch: char) -> bool {
    ch.is_whitespace()
        || !(ch.is_alphanumeric()
            || ch.is_control()
            || is_combining_mark(ch)
            || matches!(ch, '$' | '\u{a2}'..='\u{a5}' | '\u{20a0}'..='\u{20cf}'))
}

/// The options PG's libc collations behave under.
///
/// v7.39 (round 683) — `AlternateHandling::Shifted`, and it is not a
/// preference. ICU defaults to `NonIgnorable`, where punctuation carries a
/// primary weight; glibc ignores it at the primary level and only breaks
/// ties with it. Measured on PG18: `_under` sorts between `cherry` and
/// `Zebra` — as `under` — and with the ICU default it sorts before all of
/// them.
///
/// Round 678's rules missed this because the probe used single characters.
/// With one character per value every primary weight is equal, so the
/// tiebreak IS the answer, and " < _ < 1 < a" got recorded as the rule when
/// it is only the degenerate case.
fn libc_options() -> CollatorOptions {
    // `Shifted` with max_variable `Symbol`: glibc ignores punctuation and
    // symbols alike at the first three levels (`_id` sorts as `id`,
    // 'a+10' after 'a-1'), and only currency signs keep a primary weight.
    // `variable_tiebreak` supplies glibc's fourth level, which ICU lacks.
    // Measured against PostgreSQL 18.6 over 1,443 mixed strings: 4 lines
    // apart (a currency sign beside symbols and a case difference), where
    // max_variable `Punctuation` left 1,016.
    let mut o = CollatorOptions::default();
    o.alternate_handling = Some(AlternateHandling::Shifted);
    o.max_variable = Some(MaxVariable::Symbol);
    o
}
