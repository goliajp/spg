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
                    crate::auto_counter::column_counter_sequence(cat, &t.schema().name, c),
                )
            })
            .collect();
        let count = i64::try_from(n).unwrap_or(i64::MAX);
        for (i, seq) in autos {
            self.ensure_implicit_sequence(&seq);
            let Some(seed) = self.mysql_counter_next(table, i, &seq) else {
                continue;
            };
            self.advance_sequence(&seq, seed.saturating_add(count - 1));
        }
    }

    /// The value `table`'s AUTO_INCREMENT column hands out next, as SHOW
    /// CREATE TABLE and `information_schema.tables` report it: past every
    /// value reserved, not only past the rows that remain.
    pub(crate) fn mysql_next_auto(&self, table: &str) -> Option<i64> {
        let t = self.active_catalog().get(table)?;
        let (i, col) = (t.schema().columns.iter().enumerate()).find(|(_, c)| c.auto_increment)?;
        let key = &t.schema().name;
        let seq = crate::auto_counter::column_counter_sequence(self.active_catalog(), key, col);
        self.mysql_counter_next(table, i, &seq)
    }

    fn mysql_counter_next(&self, table: &str, i: usize, seq: &str) -> Option<i64> {
        let base = self.active_catalog().get(table)?.next_auto_value(i)?;
        let floor = (self.live_sequence(seq)).map_or(i64::MIN, |s| {
            if s.is_called {
                s.last_value + 1
            } else {
                s.last_value
            }
        });
        Some(base.max(floor))
    }
}
