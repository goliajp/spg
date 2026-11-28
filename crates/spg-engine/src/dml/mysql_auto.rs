//! MySQL's AUTO_INCREMENT counter, as InnoDB keeps it: an INSERT of `n`
//! rows takes its `n` values before any row is read, and keeps them
//! whatever becomes of the statement or its transaction, so a failed,
//! ignored, conflicting or rolled-back insert leaves a gap and the next
//! one does not hand its values out again. The counter is the column's
//! implicit sequence, which only moves forward.

use crate::Engine;

impl Engine {
    /// Take `n` values of each AUTO_INCREMENT column of `table` for the
    /// statement about to insert `n` rows; the rows draw them from where
    /// the counter stood.
    pub(super) fn reserve_mysql_auto(&mut self, table: &str, n: usize) {
        let Some(t) = self.active_catalog().get(table) else {
            return;
        };
        let cat = self.active_catalog();
        let autos: alloc::vec::Vec<(usize, alloc::string::String)> = (t.schema().columns.iter())
            .enumerate()
            .filter(|(_, c)| c.auto_increment)
            .map(|(i, c)| {
                (
                    i,
                    crate::auto_counter::column_counter_sequence(cat, table, c),
                )
            })
            .collect();
        let count = i64::try_from(n).unwrap_or(i64::MAX);
        for (i, seq) in autos {
            self.ensure_implicit_sequence(&seq);
            let Some(base) = self
                .active_catalog()
                .get(table)
                .and_then(|t| t.next_auto_value(i))
            else {
                continue;
            };
            let floor = self.live_sequence(&seq).map_or(i64::MIN, |s| {
                if s.is_called {
                    s.last_value + 1
                } else {
                    s.last_value
                }
            });
            let seed = base.max(floor);
            self.advance_sequence(&seq, seed.saturating_add(count - 1));
        }
    }
}
