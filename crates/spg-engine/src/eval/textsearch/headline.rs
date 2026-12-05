//! The default (single-excerpt) `ts_headline` selector, matching what
//! PostgreSQL 18.6 returns.
//!
//! The document is a run of pieces: words and the separator text between
//! them. Every cover (the earliest shortest span of words that satisfies the
//! query) proposes one excerpt: grown forward to `MinWords` but no further
//! than a good end, then backward if the text ran out, or, when the cover
//! alone reaches `MaxWords`, cut back off bad ends down to `MinWords`. A bad
//! end is a separator, or a word that is not a query match and is short
//! (`ShortWord` characters or fewer) or all digits. The excerpt with the most
//! query matches wins; on a tie the first one, unless a later one has a good
//! end where the earlier one has a bad one. With no cover the excerpt is the
//! first `MinWords` words. Edges keep whatever separator piece they land on.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::TsQueryAst;

pub(super) struct HlToken {
    pub(super) word: String,
    pub(super) lex: String,
    pub(super) sep_after: String,
    pub(super) is_match: bool,
}

pub(super) struct Limits<'a> {
    pub(super) max_words: usize,
    pub(super) min_words: usize,
    pub(super) short_word: usize,
    /// StartSel and StopSel
    pub(super) sel: [&'a str; 2],
}

#[derive(Clone, Copy)]
enum Piece {
    Lead,
    Word(usize),
    Sep(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tri {
    Yes,
    No,
    Maybe,
}

/// The excerpt as text, query matches inside the selectors.
pub(super) fn excerpt(
    tokens: &[HlToken],
    leading_sep: &str,
    query: &TsQueryAst,
    lim: &Limits,
) -> String {
    let mut pieces: Vec<Piece> = Vec::new();
    if !leading_sep.is_empty() {
        pieces.push(Piece::Lead);
    }
    let mut piece_of: Vec<usize> = Vec::with_capacity(tokens.len());
    for (i, t) in tokens.iter().enumerate() {
        piece_of.push(pieces.len());
        pieces.push(Piece::Word(i));
        if !t.sep_after.is_empty() {
            pieces.push(Piece::Sep(i));
        }
    }
    let (b, e) = choose(tokens, &pieces, &piece_of, query, lim);
    let mut out = String::new();
    for piece in &pieces[b..=e] {
        match *piece {
            Piece::Lead => out.push_str(leading_sep),
            Piece::Word(i) if tokens[i].is_match => {
                out.push_str(lim.sel[0]);
                out.push_str(&tokens[i].word);
                out.push_str(lim.sel[1]);
            }
            Piece::Word(i) => out.push_str(&tokens[i].word),
            Piece::Sep(i) => out.push_str(&tokens[i].sep_after),
        }
    }
    out
}

fn choose(
    tokens: &[HlToken],
    pieces: &[Piece],
    piece_of: &[usize],
    query: &TsQueryAst,
    lim: &Limits,
) -> (usize, usize) {
    let is_word = |k: usize| matches!(pieces[k], Piece::Word(_));
    let interesting = |k: usize| matches!(pieces[k], Piece::Word(i) if tokens[i].is_match);
    let bad = |k: usize| match pieces[k] {
        Piece::Word(i) => {
            let t = &tokens[i];
            !t.is_match
                && (t.word.chars().count() <= lim.short_word
                    || t.word.chars().all(|c| c.is_ascii_digit()))
        }
        _ => true,
    };
    let np = pieces.len();
    if np == 0 {
        return (0, 0);
    }
    let items: Vec<usize> = (0..tokens.len()).filter(|&i| tokens[i].is_match).collect();
    let mut best: Option<(usize, usize, usize)> = None;
    let mut from = 0usize;
    while let Some((cs, ce)) = cover(tokens, &items, query, from) {
        let (p, q) = (piece_of[cs], piece_of[ce]);
        let (mut curlen, mut poslen) = (0usize, 0usize);
        let (mut posb, mut pose) = (p, p);
        let mut i = p;
        while i <= q && curlen < lim.max_words {
            curlen += usize::from(is_word(i));
            poslen += usize::from(interesting(i));
            pose = i;
            i += 1;
        }
        if curlen < lim.max_words {
            // room to grow: forward to a good end at MinWords
            i -= 1;
            while i < np && curlen < lim.max_words {
                if i > q {
                    curlen += usize::from(is_word(i));
                    poslen += usize::from(interesting(i));
                }
                pose = i;
                if !bad(i) && curlen >= lim.min_words {
                    break;
                }
                i += 1;
            }
            if curlen < lim.min_words {
                // the text ran out: grow backward
                let mut j = p;
                while j > 0 {
                    j -= 1;
                    curlen += usize::from(is_word(j));
                    poslen += usize::from(interesting(j));
                    if curlen >= lim.max_words || (!bad(j) && curlen >= lim.min_words) {
                        break;
                    }
                }
                posb = j;
            }
        } else {
            // full already: cut back off bad ends, down to MinWords
            if i > q {
                i = q;
            }
            while curlen > lim.min_words && bad(i) {
                curlen -= usize::from(is_word(i));
                poslen -= usize::from(interesting(i));
                pose = i - 1;
                i -= 1;
            }
        }
        let better = match best {
            None => true,
            Some((_, be, bl)) => poslen > bl || (poslen == bl && !bad(pose) && bad(be)),
        };
        if better {
            best = Some((posb, pose, poslen));
        }
        from = cs + 1;
    }
    if let Some((b, e, _)) = best {
        return (b, e);
    }
    let mut curlen = 0usize;
    let mut e = 0usize;
    for k in 0..np {
        if curlen >= lim.min_words {
            break;
        }
        curlen += usize::from(is_word(k));
        e = k;
    }
    (0, e)
}

/// The earliest shortest word span starting at or after `from` that
/// satisfies the query, both ends on query matches.
fn cover(
    tokens: &[HlToken],
    items: &[usize],
    query: &TsQueryAst,
    from: usize,
) -> Option<(usize, usize)> {
    let first = items.partition_point(|&i| i < from);
    let s0 = *items.get(first)?;
    let end = items[first..]
        .iter()
        .copied()
        .find(|&e| eval(tokens, query, s0, e) == Tri::Yes)?;
    let mut s = s0;
    for &next in items[first + 1..].iter().take_while(|&&k| k <= end) {
        if eval(tokens, query, next, end) != Tri::Yes {
            break;
        }
        s = next;
    }
    Some((s, end))
}

/// Whether the words `s..=e` satisfy the query. A negated branch never
/// counts as satisfied, so a query that needs one has no cover.
fn eval(tokens: &[HlToken], ast: &TsQueryAst, s: usize, e: usize) -> Tri {
    match ast {
        TsQueryAst::Term { word, .. } => {
            if tokens[s..=e].iter().any(|t| t.lex == *word) {
                Tri::Yes
            } else {
                Tri::No
            }
        }
        TsQueryAst::Not(x) => match eval(tokens, x, s, e) {
            Tri::Yes => Tri::No,
            _ => Tri::Maybe,
        },
        TsQueryAst::And(l, r) => match (eval(tokens, l, s, e), eval(tokens, r, s, e)) {
            (Tri::Yes, Tri::Yes) => Tri::Yes,
            (Tri::No, _) | (_, Tri::No) => Tri::No,
            _ => Tri::Maybe,
        },
        TsQueryAst::Or(l, r) => match (eval(tokens, l, s, e), eval(tokens, r, s, e)) {
            (Tri::Yes, _) | (_, Tri::Yes) => Tri::Yes,
            (Tri::No, Tri::No) => Tri::No,
            _ => Tri::Maybe,
        },
        TsQueryAst::Phrase { .. } => {
            if ends(tokens, ast, s, e).is_empty() {
                Tri::No
            } else {
                Tri::Yes
            }
        }
    }
}

/// Word positions inside `s..=e` where a phrase operand ends.
fn ends(tokens: &[HlToken], ast: &TsQueryAst, s: usize, e: usize) -> Vec<usize> {
    match ast {
        TsQueryAst::Term { word, .. } => (s..=e).filter(|&i| tokens[i].lex == *word).collect(),
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => {
            let l = ends(tokens, left, s, e);
            let d = usize::from(*distance);
            ends(tokens, right, s, e)
                .into_iter()
                .filter(|&p| p >= d && l.contains(&(p - d)))
                .collect()
        }
        TsQueryAst::Or(l, r) | TsQueryAst::And(l, r) => {
            let (a, b) = (ends(tokens, l, s, e), ends(tokens, r, s, e));
            if matches!(ast, TsQueryAst::And(..)) && (a.is_empty() || b.is_empty()) {
                return Vec::new();
            }
            let mut v: Vec<usize> = a.into_iter().chain(b).collect();
            v.sort_unstable();
            v.dedup();
            v
        }
        TsQueryAst::Not(_) => Vec::new(),
    }
}
