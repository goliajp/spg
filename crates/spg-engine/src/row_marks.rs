//! Recording, as a materialised result is made, which notices each row's
//! computing raised; `row_notices` hands them out as the rows stream.
//!
//! PostgreSQL sends each notice ahead of the row it was raised for. SPG
//! often makes a result whole before it streams a row, so a pass whose rows
//! go out one to one and in order records, as it makes each row, how many
//! notices had been raised by then.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::Engine;

/// Where a stretch of the raised list begins, and how far into it a row had
/// got. A row's own pass is one stretch; an outer WHERE over a derived table
/// runs after every inner row is made, so it is a second.
pub(crate) type Stretch = (usize, usize);

/// A row's stretches; an unused second one is empty.
pub(crate) type RowMark = (Stretch, Stretch);

#[derive(Debug, Default)]
pub(crate) struct RowMarks {
    /// The statement the host streams, by address: a subquery or a rewritten
    /// copy never records, which leaves its notices ahead of every row.
    stmt: usize,
    /// The statement whose passes record: the streamed one, or what a
    /// rewrite that keeps its rows and their order handed the marks on to.
    at: usize,
    /// An outer SELECT reading its derived table: its WHERE picks rows.
    derived_from: usize,
    /// A UNION ALL appends its arms' rows.
    chained: bool,
    rows: Vec<RowMark>,
}

/// The raised-list length when a pass began, then per row it kept: the row's
/// place among those it read, and the length by then.
#[derive(Debug)]
pub(crate) struct MarkRecorder {
    start: usize,
    marks: Vec<(usize, usize)>,
    picks: bool,
    /// Nothing the pass evaluates can raise a notice: every mark is `start`.
    fixed: bool,
}

fn addr(stmt: &SelectStatement) -> usize {
    core::ptr::from_ref(stmt) as usize
}

fn keeps_rows_in_order(stmt: &SelectStatement) -> bool {
    stmt.order_by.is_empty()
        && !stmt.distinct
        && stmt.distinct_on.is_empty()
        && stmt.unions.is_empty()
        && !crate::window::select_has_window(stmt)
}

/// An outer SELECT that reads its derived table column for column, in order,
/// with no grouping: its rows are the inner ones its WHERE keeps.
/// Whether evaluating `stmt`'s rows can raise a notice: only a call can, a
/// function's or a subquery's.
fn may_raise(stmt: &SelectStatement) -> bool {
    let mut calls = false;
    let mut look = |e: &Expr| {
        calls |= matches!(
            e,
            Expr::FunctionCall { .. }
                | Expr::ScalarSubquery(_)
                | Expr::Exists { .. }
                | Expr::InSubquery { .. }
                | Expr::RowInSubquery { .. }
                | Expr::RowCmpSubquery { .. }
        );
    };
    for item in &stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            crate::describe::walk_expr(expr, &mut look);
        }
    }
    if let Some(w) = &stmt.where_ {
        crate::describe::walk_expr(w, &mut look);
    }
    calls
}

fn reads_derived_by_column(outer: &SelectStatement) -> bool {
    let plain = |i: &SelectItem| {
        matches!(
            i,
            SelectItem::Wildcard
                | SelectItem::QualifiedWildcard(_)
                | SelectItem::Expr {
                    expr: Expr::Column(_),
                    ..
                }
        )
    };
    keeps_rows_in_order(outer)
        && outer.group_by.is_none()
        && outer.having.is_none()
        && outer.items.iter().all(plain)
}

/// The same with no WHERE: the outer rows are the inner ones, OFFSET and
/// LIMIT aside.
pub(crate) fn reads_derived_plainly(outer: &SelectStatement) -> bool {
    outer.where_.is_none() && reads_derived_by_column(outer)
}

impl Engine {
    pub(crate) fn arm_row_marks(&self, stmt: &SelectStatement) {
        *self.row_marks.lock() = RowMarks {
            stmt: addr(stmt),
            at: addr(stmt),
            ..RowMarks::default()
        };
    }

    /// `to` makes `from`'s rows, in order: `from` with its subqueries
    /// answered, or unwrapped.
    pub(crate) fn forward_row_marks(&self, from: &SelectStatement, to: &SelectStatement) {
        let mut marks = self.row_marks.lock();
        if marks.at == addr(from) {
            marks.at = addr(to);
        }
    }

    /// The derived table an outer SELECT reads by column makes its rows.
    pub(crate) fn forward_row_marks_to_derived(
        &self,
        outer: &SelectStatement,
        inner: &SelectStatement,
    ) {
        let mut marks = self.row_marks.lock();
        if marks.at == addr(outer) && reads_derived_by_column(outer) {
            marks.at = addr(inner);
            marks.derived_from = addr(outer);
        }
    }

    /// A UNION ALL with no ORDER BY over the whole of it records each arm in
    /// turn; `chain_arm` hands the marks to the next one.
    pub(crate) fn chain_row_marks(&self, union: &SelectStatement) -> bool {
        let all = union
            .unions
            .iter()
            .all(|(k, _)| matches!(k, spg_sql::ast::UnionKind::All));
        let mut marks = self.row_marks.lock();
        let chain = all && union.order_by.is_empty() && marks.at == addr(union);
        marks.chained |= chain;
        chain
    }

    pub(crate) fn chain_arm(&self, arm: &SelectStatement) {
        self.row_marks.lock().at = addr(arm);
    }

    /// A recorder for a pass making `stmt`'s rows, when they go out one to
    /// one and in order.
    pub(crate) fn row_mark_recorder(&self, stmt: &SelectStatement) -> Option<MarkRecorder> {
        let own = keeps_rows_in_order(stmt) && self.row_marks.lock().at == addr(stmt);
        own.then(|| self.mark_recorder(false, !may_raise(stmt)))
    }

    /// The same for `stmt`'s WHERE, which may instead be the outer WHERE
    /// picking a derived table's rows.
    pub(crate) fn filter_mark_recorder(&self, stmt: &SelectStatement) -> Option<MarkRecorder> {
        let picks = self.row_marks.lock().derived_from == addr(stmt);
        if picks {
            return Some(self.mark_recorder(true, !may_raise(stmt)));
        }
        self.row_mark_recorder(stmt)
    }

    pub(crate) fn mark_recorder(&self, picks: bool, fixed: bool) -> MarkRecorder {
        MarkRecorder {
            start: self.eval_notices.lock().len(),
            marks: Vec::new(),
            picks,
            fixed,
        }
    }

    /// Row `i` of those the pass read is kept.
    pub(crate) fn mark_row(&self, recorder: &mut Option<MarkRecorder>, i: usize) {
        if let Some(r) = recorder {
            let raised = if r.fixed {
                r.start
            } else {
                self.eval_notices.lock().len()
            };
            r.marks.push((i, raised));
        }
    }

    /// The outer WHERE over a derived table is done: it picked these rows.
    pub(crate) fn finish_filter_marks(&self, recorder: Option<MarkRecorder>) {
        let Some(filter) = recorder.filter(|f| f.picks) else {
            return;
        };
        let mut marks = self.row_marks.lock();
        let picked = filter.marks.iter().map(|&(i, m)| {
            let (own, _) = *marks.rows.get(i)?;
            Some((own, (filter.start, m)))
        });
        marks.rows = picked.collect::<Option<Vec<_>>>().unwrap_or_default();
    }

    /// A pass that ran its WHERE row by row with its projection is done.
    pub(crate) fn finish_pass_marks(&self, recorder: Option<MarkRecorder>) {
        match recorder {
            Some(r) if r.picks => self.finish_filter_marks(Some(r)),
            r => self.finish_row_marks(r),
        }
    }

    pub(crate) fn finish_row_marks(&self, recorder: Option<MarkRecorder>) {
        let Some(project) = recorder else { return };
        let mut marks = self.row_marks.lock();
        if !marks.chained {
            marks.rows.clear();
        }
        let start = project.start;
        marks
            .rows
            .extend(project.marks.iter().map(|&(_, p)| ((start, p), (0, 0))));
    }

    /// `n` rows that all come out of one computation, an aggregate's: every
    /// notice raised so far goes ahead of the first.
    pub(crate) fn mark_rows_at_once(&self, stmt: &SelectStatement, n: usize) {
        let mut recorder = self.row_mark_recorder(stmt);
        for i in 0..n {
            self.mark_row(&mut recorder, i);
        }
        self.finish_row_marks(recorder);
    }

    /// The streamed SELECT's WHERE over its derived table picked these rows.
    pub(crate) fn pick_derived_rows(&self, stmt: &SelectStatement, filter: Option<MarkRecorder>) {
        if self.row_marks.lock().derived_from == addr(stmt) {
            self.finish_filter_marks(filter.map(|f| MarkRecorder { picks: true, ..f }));
        }
    }

    /// The marks of `stmt`'s result of `rows` rows, when its passes recorded
    /// every row made. OFFSET drops rows from the front, and their notices go
    /// ahead of the first row out.
    pub(crate) fn take_row_marks(&self, stmt: &SelectStatement, rows: usize) -> Vec<RowMark> {
        let marks = core::mem::take(&mut *self.row_marks.lock());
        let skip = stmt.offset_literal().map_or(0, |o| o as usize);
        if marks.stmt != addr(stmt) || marks.rows.len() < skip + rows {
            return Vec::new();
        }
        let mut kept = marks.rows;
        kept.truncate(skip + rows);
        kept.drain(..skip);
        kept
    }
}

impl MarkRecorder {
    /// One stretch per row kept.
    pub(crate) fn rows(&self) -> Vec<RowMark> {
        self.marks
            .iter()
            .map(|&(_, m)| ((self.start, m), (0, 0)))
            .collect()
    }
}
