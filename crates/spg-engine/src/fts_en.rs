//! Snowball's English stemmer (Porter2), the dictionary behind the
//! `english` configuration. Written from the published algorithm
//! description; PG 18's `english_stem` is the reference for its output.
//!
//! The word is a `Vec<char>`. A `y` that the prelude marks as a consonant
//! is held as `Y` and turned back at the end; letters outside a-z are
//! consonants.

use alloc::string::String;
use alloc::vec::Vec;

const SPECIAL: &[(&str, &str)] = &[
    ("skis", "ski"),
    ("skies", "sky"),
    ("dying", "die"),
    ("lying", "lie"),
    ("tying", "tie"),
    ("idly", "idl"),
    ("gently", "gentl"),
    ("ugly", "ugli"),
    ("early", "earli"),
    ("only", "onli"),
    ("singly", "singl"),
];

const INVARIANT: &[&str] = &["sky", "news", "howe", "atlas", "cosmos", "bias", "andes"];

const R1_PREFIXES: &[&str] = &["gener", "commun", "arsen"];

/// Words left as they are once step 1a has run.
const AFTER_1A: &[&str] = &[
    "inning", "outing", "canning", "herring", "earring", "proceed", "exceed", "succeed",
];

fn is_v(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

fn ends(w: &[char], suf: &str) -> bool {
    let n = suf.chars().count();
    w.len() >= n && w[w.len() - n..].iter().copied().eq(suf.chars())
}

fn is(w: &[char], s: &str) -> bool {
    w.iter().copied().eq(s.chars())
}

fn has_v(w: &[char]) -> bool {
    w.iter().any(|&c| is_v(c))
}

/// The suffix of `w` that is the longest entry of `list`.
fn longest<'a>(w: &[char], list: &[&'a str]) -> Option<&'a str> {
    list.iter()
        .copied()
        .filter(|s| ends(w, s))
        .max_by_key(|s| s.len())
}

fn replace(w: &mut Vec<char>, suf: &str, with: &str) {
    w.truncate(w.len() - suf.chars().count());
    w.extend(with.chars());
}

/// The position after the first consonant that follows a vowel, at or after `from`.
fn region_from(w: &[char], from: usize) -> usize {
    let mut i = from;
    while i < w.len() && !is_v(w[i]) {
        i += 1;
    }
    while i < w.len() && is_v(w[i]) {
        i += 1;
    }
    (i + 1).min(w.len())
}

fn regions(w: &[char]) -> (usize, usize) {
    let r1 = R1_PREFIXES
        .iter()
        .filter(|p| w.iter().copied().take(p.len()).eq(p.chars()))
        .map(|p| p.len())
        .max()
        .unwrap_or_else(|| region_from(w, 0));
    (r1, region_from(w, r1))
}

/// Whether `w` ends in a short syllable.
fn short_syllable(w: &[char]) -> bool {
    let n = w.len();
    if n == 2 {
        return is_v(w[0]) && !is_v(w[1]);
    }
    n >= 3
        && !is_v(w[n - 3])
        && is_v(w[n - 2])
        && !is_v(w[n - 1])
        && !matches!(w[n - 1], 'w' | 'x' | 'Y')
}

fn prelude(word: &str) -> Vec<char> {
    let mut w: Vec<char> = word.chars().collect();
    if w.first() == Some(&'\'') {
        w.remove(0);
    }
    if w.first() == Some(&'y') {
        w[0] = 'Y';
    }
    for i in 1..w.len() {
        if w[i] == 'y' && is_v(w[i - 1]) {
            w[i] = 'Y';
        }
    }
    w
}

fn step1a(w: &mut Vec<char>) {
    if let Some(s) = longest(w, &["'", "'s", "'s'"]) {
        replace(w, s, "");
    }
    match longest(w, &["sses", "ied", "ies", "s", "us", "ss"]) {
        Some("sses") => replace(w, "sses", "ss"),
        Some(s @ ("ied" | "ies")) => {
            let with = if w.len() - 3 > 1 { "i" } else { "ie" };
            replace(w, s, with);
        }
        Some("s") if w.len() >= 2 && has_v(&w[..w.len() - 2]) => {
            w.pop();
        }
        _ => {}
    }
}

fn step1b(w: &mut Vec<char>, r1: usize) {
    let Some(s) = longest(w, &["eed", "eedly", "ed", "edly", "ing", "ingly"]) else {
        return;
    };
    let stem_len = w.len() - s.len();
    if matches!(s, "eed" | "eedly") {
        if stem_len >= r1 {
            replace(w, s, "ee");
        }
        return;
    }
    if !has_v(&w[..stem_len]) {
        return;
    }
    w.truncate(stem_len);
    let n = w.len();
    if ends(w, "at") || ends(w, "bl") || ends(w, "iz") {
        w.push('e');
    } else if n >= 2
        && w[n - 1] == w[n - 2]
        && matches!(
            w[n - 1],
            'b' | 'd' | 'f' | 'g' | 'm' | 'n' | 'p' | 'r' | 't'
        )
    {
        if !(n == 3 && matches!(w[0], 'a' | 'e' | 'o')) {
            w.pop();
        }
    } else if r1 >= n && short_syllable(w) {
        w.push('e');
    }
}

fn step1c(w: &mut [char]) {
    let n = w.len();
    if n >= 3 && matches!(w[n - 1], 'y' | 'Y') && !is_v(w[n - 2]) {
        w[n - 1] = 'i';
    }
}

const STEP2: &[(&str, &str)] = &[
    ("tional", "tion"),
    ("enci", "ence"),
    ("anci", "ance"),
    ("abli", "able"),
    ("entli", "ent"),
    ("izer", "ize"),
    ("ization", "ize"),
    ("ational", "ate"),
    ("ation", "ate"),
    ("ator", "ate"),
    ("alism", "al"),
    ("aliti", "al"),
    ("alli", "al"),
    ("fulness", "ful"),
    ("ousli", "ous"),
    ("ousness", "ous"),
    ("iveness", "ive"),
    ("iviti", "ive"),
    ("biliti", "ble"),
    ("bli", "ble"),
    ("ogi", "og"),
    ("fulli", "ful"),
    ("lessli", "less"),
    ("li", ""),
];

const STEP3: &[(&str, &str)] = &[
    ("tional", "tion"),
    ("ational", "ate"),
    ("alize", "al"),
    ("icate", "ic"),
    ("iciti", "ic"),
    ("ical", "ic"),
    ("ful", ""),
    ("ness", ""),
    ("ative", ""),
];

const STEP4: &[&str] = &[
    "al", "ance", "ence", "er", "ic", "able", "ible", "ant", "ement", "ment", "ent", "ism", "ate",
    "iti", "ous", "ive", "ize", "ion",
];

/// The longest suffix from `table` that `w` ends with, when it starts in
/// the region at `r`; a longest suffix outside the region stops the step.
fn in_region<'a>(w: &[char], table: &[(&'a str, &'a str)], r: usize) -> Option<(&'a str, &'a str)> {
    let (suf, with) = table
        .iter()
        .copied()
        .filter(|(s, _)| ends(w, s))
        .max_by_key(|(s, _)| s.len())?;
    (w.len() - suf.chars().count() >= r).then_some((suf, with))
}

fn step2(w: &mut Vec<char>, r1: usize) {
    let Some((suf, with)) = in_region(w, STEP2, r1) else {
        return;
    };
    let before = w.len().checked_sub(suf.len() + 1).map(|i| w[i]);
    let ok = match suf {
        "ogi" => before == Some('l'),
        "li" => matches!(
            before,
            Some('c' | 'd' | 'e' | 'g' | 'h' | 'k' | 'm' | 'n' | 'r' | 't')
        ),
        _ => true,
    };
    if ok {
        replace(w, suf, with);
    }
}

fn step3(w: &mut Vec<char>, r1: usize, r2: usize) {
    let Some((suf, with)) = in_region(w, STEP3, r1) else {
        return;
    };
    if suf != "ative" || w.len() - suf.len() >= r2 {
        replace(w, suf, with);
    }
}

fn step4(w: &mut Vec<char>, r2: usize) {
    let Some(suf) = longest(w, STEP4) else {
        return;
    };
    let at = w.len() - suf.len();
    if at < r2 {
        return;
    }
    if suf != "ion" || (at > 0 && matches!(w[at - 1], 's' | 't')) {
        w.truncate(at);
    }
}

fn step5(w: &mut Vec<char>, r1: usize, r2: usize) {
    let n = w.len();
    match w.last() {
        Some('e') if n > r2 || (n > r1 && !short_syllable(&w[..n - 1])) => {
            w.pop();
        }
        Some('l') if n > r2 && n >= 2 && w[n - 2] == 'l' => {
            w.pop();
        }
        _ => {}
    }
}

/// Snowball's English stem of `word`, which must already be lowercase.
pub(crate) fn stem_en(word: &str) -> String {
    if let Some((_, s)) = SPECIAL.iter().find(|(w, _)| *w == word) {
        return String::from(*s);
    }
    if INVARIANT.contains(&word) || word.chars().count() <= 2 {
        return String::from(word);
    }
    let mut w = prelude(word);
    let (r1, r2) = regions(&w);
    step1a(&mut w);
    if AFTER_1A.iter().any(|x| is(&w, x)) {
        return w.into_iter().collect();
    }
    step1b(&mut w, r1);
    step1c(&mut w);
    step2(&mut w, r1);
    step3(&mut w, r1, r2);
    step4(&mut w, r2);
    step5(&mut w, r1, r2);
    w.into_iter()
        .map(|c| if c == 'Y' { 'y' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::stem_en;

    #[test]
    fn porter2_cases() {
        for (w, s) in [
            ("quickly", "quick"),
            ("generously", "generous"),
            ("happily", "happili"),
            ("caresses", "caress"),
            ("ponies", "poni"),
            ("ties", "tie"),
            ("dying", "die"),
            ("running", "run"),
            ("relational", "relat"),
            ("hopefulness", "hope"),
            ("innings", "inning"),
            ("proceed", "proceed"),
        ] {
            assert_eq!(stem_en(w), s, "{w}");
        }
    }
}
