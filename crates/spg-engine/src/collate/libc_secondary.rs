//! The second level of PostgreSQL's libc collations (`en_US.utf8` and the
//! other glibc locales), where it differs from ICU's.
//!
//! glibc orders the second level of digits, currency signs, punctuation
//! and other symbols backward, a run of them at a time, and its `strcoll`
//! leaves one character of such a run out of that level: when the run is
//! followed by a letter, the run's next-to-last character contributes no
//! second-level weight. PostgreSQL compares with `strcoll`, so this is
//! what PG 18.6 answers (its image ships glibc 2.41):
//!
//! ```text
//!   '!$c' < '$!C'    PG f   ('$!C' loses the `$`, so it is shorter at level 2)
//!   '$!c' < '!$C'    PG t
//!   '1!é' < '1É'     PG f   ('1!é' compares as `é` against `1É` at level 2)
//!   '1!!é' < '1É'    PG t   (the dropped character is the second `!`)
//!   '1!1é' < '11É'   PG t   (`11É` loses its first `1`)
//! ```
//!
//! ICU has no such level, so a value's secondary weights are taken from
//! the value with that character removed, and its other levels from the
//! value itself. A character that carries no secondary weight (white
//! space, punctuation and the other variable-weighted symbols) changes
//! nothing when it is the one left out.

use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use icu_collator::CollatorBorrowed;

/// ICU's separator between the levels of a sort key; no weight byte is 1.
const LEVEL_SEPARATOR: u8 = 1;

/// Whether `name` (as performed) is a libc collation: PG spells those
/// `en_US`, `en_US.utf8`, `de_DE.UTF-8`; its ICU ones carry a hyphen
/// before any encoding (`en-US-x-icu`, `und-x-icu`), and its root
/// spellings are ICU's.
pub(super) fn is_libc_name(name: &str) -> bool {
    let head = name.split(['.', '@']).next().unwrap_or(name);
    !head.contains('-') && super::normalise(name) != "und"
}

/// Whether glibc orders this character's second level backward: all but
/// letters (digits, currency, punctuation, symbols, spaces, marks).
fn backward(ch: char) -> bool {
    !ch.is_alphabetic()
}

/// `s` without the characters glibc leaves out of the second level, or
/// `None` when it leaves out none that carry a secondary weight.
pub(super) fn secondary_view(s: &str) -> Option<String> {
    let mut dropped: Vec<core::ops::Range<usize>> = Vec::new();
    // the last two characters of the current backward run, latest first
    let mut last: Option<(usize, char)> = None;
    let mut before_last: Option<(usize, char)> = None;
    for (at, ch) in s.char_indices() {
        if backward(ch) {
            before_last = last;
            last = Some((at, ch));
            continue;
        }
        if let (Some(_), Some((p, c))) = (last, before_last)
            && !super::rules::is_variable_weight(c)
        {
            dropped.push(p..p + c.len_utf8());
        }
        last = None;
        before_last = None;
    }
    if dropped.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    for r in dropped {
        out.push_str(&s[from..r.start]);
        from = r.end;
    }
    out.push_str(&s[from..]);
    Some(out)
}

/// `c`'s sort key for `s`, with the secondary level taken from `view`.
pub(super) fn sort_key(c: &CollatorBorrowed<'_>, s: &str, view: Option<&str>) -> Vec<u8> {
    let mut key = Vec::new();
    let Ok(()) = c.write_sort_key_to(s, &mut key);
    let Some(view) = view else {
        return key;
    };
    let mut other = Vec::new();
    let Ok(()) = c.write_sort_key_to(view, &mut other);
    let (from, to) = secondary_span(&key);
    let (vfrom, vto) = secondary_span(&other);
    let mut out = Vec::with_capacity(key.len());
    out.extend_from_slice(&key[..from]);
    out.extend_from_slice(&other[vfrom..vto]);
    out.extend_from_slice(&key[to..]);
    out
}

/// The byte range of the secondary level in an ICU sort key: after the
/// first separator, up to the next one (or the end).
fn secondary_span(key: &[u8]) -> (usize, usize) {
    let Some(p) = key.iter().position(|&b| b == LEVEL_SEPARATOR) else {
        return (key.len(), key.len());
    };
    let from = p + 1;
    let to = key[from..]
        .iter()
        .position(|&b| b == LEVEL_SEPARATOR)
        .map_or(key.len(), |q| from + q);
    (from, to)
}

/// The collation's own ordering of `a` and `b`, before any tiebreak.
pub(super) fn compare(c: &CollatorBorrowed<'_>, libc: bool, a: &str, b: &str) -> Ordering {
    if !libc {
        return c.compare(a, b);
    }
    match (secondary_view(a), secondary_view(b)) {
        (None, None) => c.compare(a, b),
        (va, vb) => sort_key(c, a, va.as_deref()).cmp(&sort_key(c, b, vb.as_deref())),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_libc_name, secondary_view};

    #[test]
    fn libc_names_are_told_from_icu_ones() {
        for name in ["en_US", "en_US.utf8", "en_US.UTF-8", "de_DE.UTF-8@euro"] {
            assert!(is_libc_name(name), "{name}");
        }
        for name in ["en-US-x-icu", "und-x-icu", "unicode", "default"] {
            assert!(!is_libc_name(name), "{name}");
        }
    }

    #[test]
    fn the_next_to_last_of_a_run_before_a_letter_is_left_out() {
        assert_eq!(secondary_view("$!C").as_deref(), Some("!C"));
        assert_eq!(secondary_view("!$c"), None);
        assert_eq!(secondary_view("!1!é").as_deref(), Some("!!é"));
        assert_eq!(secondary_view("11É").as_deref(), Some("1É"));
        assert_eq!(secondary_view("a1!b2!c").as_deref(), Some("a!b!c"));
        // a run that ends the value, or a single character, keeps all
        assert_eq!(secondary_view("c$!"), None);
        assert_eq!(secondary_view("1c"), None);
        // the left-out character is punctuation: nothing changes
        assert_eq!(secondary_view("1!!é"), None);
    }
}
