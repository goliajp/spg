//! Which sides of a joined row an outer join padded with NULLs.

use super::EvalContext;

impl EvalContext<'_> {
    /// Note which sides of the joined row `tuple` (row numbers per source,
    /// `usize::MAX` for a side the join padded) were padded; `offsets`
    /// are where each source's columns start.
    pub(crate) fn note_padded(&self, offsets: &[usize], tuple: &[usize]) {
        let mut padded = self.padded.borrow_mut();
        if padded.is_empty() && !tuple.contains(&usize::MAX) {
            return;
        }
        padded.clear();
        for (k, _) in tuple.iter().enumerate().filter(|(_, r)| **r == usize::MAX) {
            if let (Some(&from), Some(&to)) = (offsets.get(k), offsets.get(k + 1)) {
                padded.push((from, to));
            }
        }
    }
}
