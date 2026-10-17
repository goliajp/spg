//! Handing a materialised result's notices to a host's stream row by row,
//! by the marks `row_marks` recorded as the rows were made.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::SelectStatement;

use crate::row_marks::{MarkRecorder, RowMark};
use crate::{Engine, NoticeSeverity};

/// A materialised result's notices, held back and handed to the host's
/// stream row by row; whatever is left goes back when this drops, ahead of
/// the statement's completion or its error.
#[derive(Debug)]
pub struct RowNotices<'e> {
    eng: &'e Engine,
    held: Vec<(NoticeSeverity, String)>,
    rows: Vec<RowMark>,
    released: Vec<bool>,
}

impl RowNotices<'_> {
    /// Puts what computing row `i` raised, and anything raised before its
    /// first pass began, where the host's next take finds it.
    pub fn before_row(&mut self, i: usize) {
        let Some(&(own, outer)) = self.rows.get(i) else {
            return;
        };
        self.release(0, own.0);
        self.release(own.0, own.1);
        self.release(outer.0, outer.1);
    }

    fn release(&mut self, from: usize, to: usize) {
        let to = to.min(self.held.len());
        let mut out = Vec::new();
        for k in from.min(to)..to {
            if !self.released[k] {
                self.released[k] = true;
                out.push(self.held[k].clone());
            }
        }
        if !out.is_empty() {
            self.eng.eval_notices.lock().extend(out);
        }
    }
}

impl Drop for RowNotices<'_> {
    fn drop(&mut self) {
        self.release(0, self.held.len());
    }
}

impl Engine {
    /// The notices of `stmt`'s result of `rows` rows, held back row by row
    /// when its passes recorded every row made.
    pub(crate) fn row_notices(&self, stmt: &SelectStatement, rows: usize) -> RowNotices<'_> {
        let rows = self.take_row_marks(stmt, rows);
        self.held_row_notices(rows)
    }

    /// A stream's notices held back by the marks a joinless WHERE recorded,
    /// one per row it streams.
    pub(crate) fn filter_notices(&self, filter: Option<&MarkRecorder>) -> RowNotices<'_> {
        self.held_row_notices(filter.map_or_else(Vec::new, MarkRecorder::rows))
    }

    fn held_row_notices(&self, rows: Vec<RowMark>) -> RowNotices<'_> {
        let mut raised = self.eval_notices.lock();
        // nothing raised, nothing to hold back
        let (held, rows) = if rows.is_empty() || raised.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            (core::mem::take(&mut *raised), rows)
        };
        drop(raised);
        RowNotices {
            eng: self,
            released: alloc::vec![false; held.len()],
            held,
            rows,
        }
    }
}
