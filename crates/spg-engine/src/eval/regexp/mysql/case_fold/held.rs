//! Which of the characters with a case or a folding a set holds.

use alloc::vec::Vec;

use super::tables::CASED;

/// The characters of the [`CASED`] spans, a bit for each in their order.
pub(super) struct Held(Vec<u64>);

impl Held {
    pub(super) fn none() -> Self {
        let characters: usize = CASED.iter().map(|&(lo, hi)| span_len(lo, hi)).sum();
        Self(alloc::vec![0; characters.div_ceil(64)])
    }

    pub(super) fn add_range(&mut self, a: char, b: char) {
        for (lo, hi, base) in spans() {
            for c in lo.max(a)..=hi.min(b) {
                let at = base + (c as usize - lo as usize);
                self.0[at / 64] |= 1 << (at % 64);
            }
        }
    }

    pub(super) fn has(&self, c: char) -> bool {
        spans()
            .find(|&(_, hi, _)| c <= hi)
            .is_some_and(|(lo, _, base)| lo <= c && self.bit(base + (c as usize - lo as usize)))
    }

    /// The characters held, in order.
    pub(super) fn chars(&self) -> impl Iterator<Item = char> + '_ {
        spans().flat_map(move |(lo, hi, base)| {
            (lo..=hi)
                .enumerate()
                .filter(move |&(i, _)| self.bit(base + i))
                .map(|(_, c)| c)
        })
    }

    pub(super) fn join(&mut self, other: &Self) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= b);
    }

    pub(super) fn join_complement(&mut self, other: &Self) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= !b);
    }

    pub(super) fn intersect(&mut self, other: &Self) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a &= b);
    }

    pub(super) fn remove(&mut self, other: &Self) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a &= !b);
    }

    fn bit(&self, at: usize) -> bool {
        self.0[at / 64] >> (at % 64) & 1 == 1
    }
}

/// The spans, each with the number of characters before it.
fn spans() -> impl Iterator<Item = (char, char, usize)> {
    CASED.iter().scan(0, |before, &(lo, hi)| {
        let base = *before;
        *before += span_len(lo, hi);
        Some((lo, hi, base))
    })
}

fn span_len(lo: char, hi: char) -> usize {
    hi as usize - lo as usize + 1
}
