//! A tsvector's lexemes and positions: their order, their positions tidied
//! as PostgreSQL 18.6 keeps them, and their weights.

use alloc::vec::Vec;

use spg_storage::{TsLexeme, TsPos};

/// Positions sorted, one of each, a repeated one keeping its greatest weight.
pub(crate) fn tidy_positions(positions: &mut Vec<TsPos>) {
    positions.sort_unstable_by_key(|p| p.pos);
    positions.dedup_by(|later, kept| {
        let same = later.pos == kept.pos;
        if same {
            kept.weight = kept.weight.max(later.weight);
        }
        same
    });
}

/// `unnest(tsvector)`'s positions and weights of a lexeme, NULL for one
/// without positions.
pub(crate) fn unnest_columns(
    l: &TsLexeme,
) -> (spg_storage::Value<'static>, spg_storage::Value<'static>) {
    use spg_storage::Value;
    if l.positions.is_empty() {
        return (Value::Null, Value::Null);
    }
    let pos = l
        .positions
        .iter()
        .map(|p| Some(i16::try_from(p.pos).unwrap_or(i16::MAX)));
    let letter = |p: &TsPos| Some(char::from(b'D' - p.weight).into());
    (
        Value::SmallIntArray(pos.collect()),
        Value::TextArray(l.positions.iter().map(letter).collect()),
    )
}

/// The fields in the anonymous record returned by a target-list unnest.
pub(crate) fn unnest_record_fields() -> Vec<(u32, spg_storage::DataType)> {
    use spg_storage::DataType;
    alloc::vec![
        (25, DataType::Text),
        (1005, DataType::SmallIntArray),
        (1009, DataType::TextArray),
    ]
}

pub(crate) fn unnest_record(lexeme: &TsLexeme) -> spg_storage::Value<'static> {
    use alloc::string::ToString;
    use spg_storage::Value;
    let (positions, weights) = unnest_columns(lexeme);
    Value::Composite(alloc::vec![
        ("lexeme".to_string(), Value::text(lexeme.word.clone())),
        ("positions".to_string(), positions),
        ("weights".to_string(), weights),
    ])
}

/// The size PG stores a tsvector in: a header, an entry per lexeme, the
/// words, and each one's positions after a count at an even offset.
fn stored_size(v: &[TsLexeme]) -> usize {
    let body = v.iter().fold(0, |at, l| match l.positions.len() {
        0 => at + l.word.len(),
        n => (at + l.word.len()).next_multiple_of(2) + 2 + 2 * n,
    });
    8 + 4 * v.len() + body
}

/// PG's B-tree order of tsvectors: by the size of the stored value (a
/// header, an entry per lexeme, the words, and each one's positions after
/// a count), then by lexeme count, then lexeme by lexeme:
/// one with positions first, by word, more positions first, then each
/// position, the later first, and its weight, the heavier first.
pub(crate) fn tsvector_cmp(a: &[TsLexeme], b: &[TsLexeme]) -> core::cmp::Ordering {
    let size = stored_size;
    let lexeme = |x: &TsLexeme, y: &TsLexeme| {
        (y.positions
            .is_empty()
            .cmp(&x.positions.is_empty())
            .reverse())
        .then_with(|| x.word.as_bytes().cmp(y.word.as_bytes()))
        .then_with(|| y.positions.len().cmp(&x.positions.len()))
        .then_with(|| {
            let at = |p: &TsPos| (p.pos, p.weight);
            let (xs, ys) = (x.positions.iter().map(at), y.positions.iter().map(at));
            ys.cmp(xs)
        })
    };
    (size(a).cmp(&size(b)))
        .then_with(|| a.len().cmp(&b.len()))
        .then_with(|| {
            (a.iter().zip(b))
                .map(|(x, y)| lexeme(x, y))
                .find(|o| o.is_ne())
                .unwrap_or(core::cmp::Ordering::Equal)
        })
}

/// A sort key ordering tsvectors as [`tsvector_cmp`] does, its parts
/// compared in turn.
pub(crate) fn tsvector_order_key(v: &[TsLexeme]) -> crate::orderby::OrderKey {
    use crate::orderby::OrderKey::{Array, Bytes, Int};
    let n = |x: usize| Int(i128::try_from(x).unwrap_or(i128::MAX));
    let mut key = alloc::vec![n(stored_size(v)), n(v.len())];
    for l in v {
        key.push(Int(i128::from(l.positions.is_empty())));
        key.push(Bytes(l.word.as_bytes().into()));
        key.push(Int(-i128::from(
            u16::try_from(l.positions.len()).unwrap_or(u16::MAX),
        )));
        key.extend(
            l.positions
                .iter()
                .map(|p| Int(-(i128::from(p.pos) * 4 + i128::from(p.weight)))),
        );
    }
    Array(key)
}

/// Whether a position's weight is among `weights` (`0` = any).
pub(crate) fn weighs(weights: u8, p: &TsPos) -> bool {
    weights == 0 || weights & (1 << p.weight) != 0
}

/// The lexemes a query term matches: those starting with its word for a
/// prefix term (bit 4 of the mask, `fox:*`), else the one equal to it,
/// and only those at a position of an accepted weight (the low four bits).
pub(super) fn matching_lexemes<'v>(
    vec: &'v [TsLexeme],
    word: &'v str,
    mask: u8,
) -> impl Iterator<Item = &'v TsLexeme> {
    let prefix = mask & 0x10 != 0;
    let weights = mask & 0x0f;
    let from = match vec.binary_search_by(|l| l.word.as_str().cmp(word)) {
        _ if prefix => vec,
        Ok(i) => &vec[i..=i],
        Err(_) => &[],
    };
    // a lexeme with no positions has no weight to refuse
    from.iter().filter(move |l| {
        l.word.starts_with(word)
            && (l.positions.is_empty() || l.positions.iter().any(|p| weighs(weights, p)))
    })
}
