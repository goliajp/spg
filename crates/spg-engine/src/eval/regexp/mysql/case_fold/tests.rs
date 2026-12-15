use super::sets::range_members;
use super::*;

#[test]
fn the_table_is_sorted_and_each_one_letter_folding_is_its_own() {
    assert!(FOLDS.windows(2).all(|w| w[0].0 < w[1].0));
    for &(k, _) in FOLDS {
        if let Fold::One(f) = fold_of(k) {
            assert!(fold_of(f) == Fold::One(f), "{k:?}");
        }
    }
}

#[test]
fn classes_are_symmetric() {
    for (a, b) in [
        ('ǅ', 'ǆ'),
        ('Ǆ', 'ǅ'),
        ('ς', 'Σ'),
        ('ſ', 'S'),
        ('K', '\u{212A}'),
        ('ß', 'ẞ'),
    ] {
        assert!(members(a, fold_of(a)).contains(&b), "{a} {b}");
        assert!(members(b, fold_of(b)).contains(&a), "{b} {a}");
    }
    assert!(!members('i', fold_of('i')).contains(&'ı'));
}

#[test]
fn one_letter_lists_the_one_character_foldings() {
    let from_folds: Vec<(char, char)> = FOLDS
        .iter()
        .filter_map(|&(k, _)| match fold_of(k) {
            Fold::One(one) => Some((k, one)),
            Fold::Many(_) => None,
        })
        .collect();
    assert_eq!(ONE_LETTER, &from_folds[..]);
}

#[test]
fn many_lists_the_multi_letter_foldings_by_folding() {
    let mut from_folds: Vec<(&str, char)> = FOLDS
        .iter()
        .filter(|&&(_, f)| f.chars().nth(1).is_some())
        .map(|&(k, f)| (f, k))
        .collect();
    from_folds.sort_unstable();
    assert_eq!(MANY, &from_folds[..]);
    let run: Vec<char> = "ss".chars().collect();
    assert_eq!(folding_to(&run).collect::<Vec<_>>(), ['\u{DF}', '\u{1E9E}']);
}

#[test]
fn pairs_lists_how_every_multi_letter_folding_starts() {
    let mut from_folds: Vec<(char, char)> = MANY
        .iter()
        .filter_map(|&(f, _)| {
            let mut chars = f.chars();
            Some((chars.next()?, chars.next()?))
        })
        .collect();
    from_folds.dedup();
    assert_eq!(PAIRS, &from_folds[..]);
}

#[test]
fn a_character_outside_the_cased_spans_is_only_itself() {
    for &(_, to) in ONE_LETTER {
        assert!(cased(to), "{to:?}");
    }
    for c in (0..0x3_0000)
        .filter_map(char::from_u32)
        .filter(|&c| !cased(c))
    {
        assert_eq!(members(c, fold_of(c)), [c], "{c:?}");
    }
}

#[test]
fn ascii_members_are_what_the_case_tables_give() {
    for c in (0..0x80u8).map(char::from) {
        let fold = fold_of(c);
        let mut found = Vec::new();
        near(c, &mut found);
        if let Fold::One(f) = fold {
            near(f, &mut found);
        }
        for &(k, _) in FOLDS {
            near(k, &mut found);
        }
        found.retain(|&m| fold_of(m) == fold);
        found.sort_unstable();
        found.dedup();
        assert_eq!(ascii_members(c), found, "{c:?}");
    }
}

#[test]
fn every_character_with_a_case_is_in_a_cased_span() {
    let spanned = |c: char| CASED.iter().any(|&(lo, hi)| (lo..=hi).contains(&c));
    assert!(CASED.windows(2).all(|w| w[0].1 < w[1].0));
    for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
        let mut forms = Vec::new();
        near(c, &mut forms);
        let folds = FOLDS.binary_search_by_key(&c, |&(k, _)| k).is_ok();
        if folds || forms.iter().any(|&f| f != c) {
            assert!(spanned(c), "{c:?}");
        }
    }
}

#[test]
fn members_are_every_character_of_the_same_folding() {
    let by_scan = |c: char| {
        let fold = fold_of(c);
        let mut found = Vec::new();
        near(c, &mut found);
        if let Fold::One(f) = fold {
            near(f, &mut found);
        }
        for &(k, _) in FOLDS {
            near(k, &mut found);
        }
        found.retain(|&m| fold_of(m) == fold);
        found.sort_unstable();
        found.dedup();
        found
    };
    let spans = CASED.iter().flat_map(|&(lo, hi)| lo..=hi);
    for c in spans.chain(FOLDS.iter().flat_map(|&(_, f)| f.chars())) {
        assert_eq!(members(c, fold_of(c)), by_scan(c), "{c:?}");
    }
}

#[test]
fn a_range_adds_its_case_equivalents_as_runs() {
    let folded = |a: char, b: char| {
        let mut out = Vec::new();
        range_members(a, b, &mut out);
        alloc::format!("{out:?}")
    };
    assert_eq!(
        folded('a', 'z'),
        "[Range('A', 'Z'), Single('\u{17f}'), Single('\u{212a}')]"
    );
    assert_eq!(folded('\u{4E00}', '\u{9FA5}'), "[]");
    // every character of the range read, one form at a time
    let by_scan = |a: char, b: char| {
        let mut found = Vec::new();
        for c in a..=b {
            near(c, &mut found);
        }
        for &(k, folded) in FOLDS {
            let mut chars = folded.chars();
            if let (Some(f), None) = (chars.next(), chars.next())
                && ((a..=b).contains(&k) || found.contains(&f) || (a..=b).contains(&f))
            {
                found.push(k);
                near(f, &mut found);
            }
        }
        found.retain(|c| !(a..=b).contains(c));
        found.sort_unstable();
        found.dedup();
        found
    };
    for (a, b) in [
        ('\u{0}', '\u{2FF}'),
        ('\u{370}', '\u{3FF}'),
        ('\u{400}', '\u{4FF}'),
        ('\u{1E00}', '\u{1FFF}'),
        ('\u{2100}', '\u{2BFF}'),
        ('\u{0}', '\u{10FFFF}'),
    ] {
        let mut out = Vec::new();
        range_members(a, b, &mut out);
        let chars: Vec<char> = out
            .iter()
            .flat_map(|m| match *m {
                ClassMember::Single(c) => c..=c,
                ClassMember::Range(lo, hi) => lo..=hi,
                _ => unreachable!("ranges only add characters"),
            })
            .collect();
        assert_eq!(chars, by_scan(a, b), "{a:?}-{b:?}");
    }
    assert_eq!(folded('σ', 'σ'), "[Single('Σ'), Single('ς')]");
}

#[test]
fn a_character_without_cases_adds_no_member() {
    // the class behind `.` is compared with every character of a subject
    let mut dot = super::super::LINE_TERMINATORS
        .iter()
        .copied()
        .map(ClassMember::Single)
        .collect::<Vec<_>>();
    super::sets::fold_set(&mut dot, None);
    assert_eq!(dot.len(), super::super::LINE_TERMINATORS.len());
    let mut letter = alloc::vec![ClassMember::Single('s')];
    super::sets::fold_set(&mut letter, None);
    assert_eq!(letter.len(), 3);
}
