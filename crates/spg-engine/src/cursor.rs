//! v7.39 (round 218) — server-side cursors (`DECLARE / FETCH / MOVE /
//! CLOSE`), the canonical driver path for streaming large result sets
//! (psycopg2 named cursors, JDBC `setFetchSize`). SPG materializes the
//! query at DECLARE (INSENSITIVE semantics — the only behaviour PG
//! actually provides) and serves FETCH / MOVE slices off the stored rows with a PG-position model:
//!
//!   pos ∈ 0..=n+1 — 0 = before first row, i = on row i (1-based),
//!   n+1 = after last row.
//!
//! Live-PG18.4 differential (2026-07-18) pinned the semantics: DECLARE
//! outside a transaction → 25P01; FETCH past the end → 0 rows (no
//! error); a default (no SCROLL keyword) cursor allows backward fetch
//! (PG only rejects it for explicit NO SCROLL, 55000 + HINT); WITH HOLD
//! survives COMMIT; ROLLBACK closes cursors not held by an earlier
//! commit; FETCH/CLOSE on an unknown name → 34000.

use alloc::string::String;
use alloc::vec::Vec;

mod current_of;
pub(crate) mod declaration;
pub(crate) mod exposed;
mod lazy;
pub(crate) mod placing;
pub(crate) use declaration::unnamed_portal;

use spg_sql::ast::{CursorDirection, SelectStatement};
use spg_sql::cursor_option::CursorOption;
use spg_storage::Row;

use crate::replay_mode::{Reading, reading};
use crate::{ColumnSchema, EngineError};

/// A cursor that produces its rows on demand instead of at DECLARE.
///
/// Only the scan shape qualifies — one table, an optional WHERE, a
/// projection, and nothing that needs the whole input before the first
/// output row (no ORDER BY, GROUP BY, DISTINCT, join, aggregate,
/// subquery, set operation, or LIMIT). For that shape the resumable
/// state is one hot-tier index, so a FETCH walks forward from where the previous one stopped.
///
/// The statement is kept rather than a prepared plan: rebuilding the
/// projection per batch is per-statement setup, not per-row work, and
/// keeping it avoids a second lifetime-bound plan representation inside the cursor.
#[derive(Debug, Clone)]
pub(crate) struct LazyScan {
    pub stmt: SelectStatement,
    pub table: String,
    pub alias: String,
    /// The snapshot DECLARE ran under, reused by every batch.
    ///
    /// Taking a fresh one per batch would make the cursor sensitive to
    /// commits that land between two FETCHes: outside RR/SER,
    /// `current_snapshot` is per-statement, so a row another connection
    /// committed after DECLARE would appear mid-drain. PG pins the
    /// cursor's snapshot at DECLARE even in READ COMMITTED, and the
    /// eager path gets this for free by reading everything up front.
    pub snapshot: spg_storage::snapshot::Snapshot,
    /// The last row the cursor consumed, and the slot it sat in.
    ///
    /// The id is the authority and the slot is a hint: `vacuum` rebuilds the row vector when it reclaims tombstones, so a bare index would
    /// point somewhere else afterwards and the drain would skip or
    /// repeat rows. `None` before the first batch.
    pub last_rowid: Option<spg_storage::row_header::RowId>,
    pub slot_hint: usize,
    /// The scan reached the end of the table; `rows` is now the whole
    /// result and the cursor behaves exactly like an eager one.
    pub done: bool,
}

/// One open cursor: its rows and position.
///
/// `rows` is the whole result for an eagerly materialized cursor, and
/// the prefix produced so far for a [`LazyScan`] one. Backward motion
/// therefore never needs to produce anything: a client can only move
/// back over rows it has already moved forward through.
#[derive(Debug, Clone)]
pub(crate) struct OpenCursor {
    pub columns: Vec<ColumnSchema>,
    pub rows: Vec<Row<'static>>,
    /// PG position model: 0 = before first, `i` = on row i (1-based),
    /// `rows.len() + 1` = after last.
    pub pos: usize,
    /// `Some(false)` = explicit NO SCROLL (backward fetch errors 55000).
    pub scroll: Option<bool>,
    /// Declared WITH HOLD — survives its transaction's COMMIT.
    pub hold: bool,
    /// Set at COMMIT for WITH HOLD cursors: an already-held cursor
    /// survives a LATER transaction's ROLLBACK too.
    pub held: bool,
    /// `Some` while the cursor still produces rows on demand. `None`
    /// for an eagerly materialized cursor, and for a lazy one whose
    /// scan has run out (at which point the two are indistinguishable).
    pub lazy: Option<LazyScan>,
    /// A writing statement a routine opened it for, run by the first motion
    /// read as the text that opened it was.
    pub pending: Option<(alloc::boxed::Box<spg_sql::ast::Statement>, Reading)>,
    /// The tables its rows stand for rows of; see `current_of`.
    pub sources: Vec<current_of::Source>,
    /// What `pg_cursors` reports besides.
    pub source: String,
    pub binary: bool,
    pub created: Option<i64>,
}

/// Rows a FETCH returns plus the count a MOVE reports. FETCH streams
/// `rows`; MOVE reports `rows.len()` in its command tag and discards them.
pub(crate) struct FetchSlice {
    pub rows: Vec<Row<'static>>,
}

impl OpenCursor {
    /// Would this direction move backward from `pos`? (What NO SCROLL
    /// rejects.) PG rejects PRIOR / BACKWARD / negative counts / any
    /// ABSOLUTE-RELATIVE landing before the current position.
    fn is_backward(&self, d: CursorDirection) -> bool {
        let n = self.rows.len();
        match d {
            CursorDirection::Prior | CursorDirection::BackwardAll => true,
            CursorDirection::Backward(k) => k > 0,
            CursorDirection::Count(k) => k < 0,
            CursorDirection::First => self.pos > 1,
            CursorDirection::Last => self.pos > n + 1,
            CursorDirection::Absolute(k) => {
                let target = absolute_pos(k, n);
                target < self.pos
            }
            CursorDirection::Relative(k) => k < 0,
            CursorDirection::Next | CursorDirection::All => false,
        }
    }

    /// Execute a FETCH (or MOVE — identical motion, caller discards rows).
    /// Returns the fetched rows in emission order; `self.pos` advances the way PG's cursor does.
    pub fn fetch(&mut self, d: CursorDirection, name: &str) -> Result<FetchSlice, EngineError> {
        if self.scroll == Some(false) && self.is_backward(d) {
            // PG's main message carries no cursor name; the HINT rides a
            // separate diag field (pgwire splits on "\nHINT:  ").
            let _ = name;
            return Err(declaration::refused(
                "55000",
                String::from(
                    "cursor can only scan forward\nHINT:  Declare it with SCROLL option to enable backward scan.",
                ),
            ));
        }
        let n = self.rows.len();
        let mut out: Vec<Row<'static>> = Vec::new();
        match d {
            CursorDirection::Next => self.step_forward(1, &mut out),
            CursorDirection::Count(k) => {
                if k >= 0 {
                    self.step_forward(k as usize, &mut out);
                } else {
                    self.step_backward(k.unsigned_abs() as usize, &mut out);
                }
            }
            CursorDirection::All => self.step_forward(usize::MAX, &mut out),
            CursorDirection::Prior => self.step_backward(1, &mut out),
            CursorDirection::Backward(k) => {
                if k >= 0 {
                    self.step_backward(k as usize, &mut out);
                } else {
                    self.step_forward(k.unsigned_abs() as usize, &mut out);
                }
            }
            CursorDirection::BackwardAll => self.step_backward(usize::MAX, &mut out),
            CursorDirection::First => self.land_on(1, &mut out),
            CursorDirection::Last => self.land_on(n, &mut out),
            CursorDirection::Absolute(k) => {
                let target = absolute_pos(k, n);
                self.land_on_clamped(target, &mut out);
            }
            CursorDirection::Relative(k) => {
                let target = self.pos.saturating_add_signed(k as isize);
                self.land_on_clamped(target, &mut out);
            }
        }
        Ok(FetchSlice { rows: out })
    }

    /// Move forward up to `k` rows, emitting each; position lands on the
    /// last emitted row, or after-last when the set is exhausted.
    fn step_forward(&mut self, k: usize, out: &mut Vec<Row<'static>>) {
        let n = self.rows.len();
        let mut taken = 0usize;
        while taken < k && self.pos <= n {
            if self.pos == n {
                // On the last row already — the next step exits the set.
                self.pos = n + 1;
                break;
            }
            self.pos += 1;
            out.push(self.rows[self.pos - 1].clone());
            taken += 1;
        }
    }

    /// Move backward up to `k` rows (emitting in reverse order); position
    /// lands on the last emitted row, or before-first when exhausted.
    fn step_backward(&mut self, k: usize, out: &mut Vec<Row<'static>>) {
        let mut taken = 0usize;
        while taken < k && self.pos >= 1 {
            if self.pos == 1 {
                self.pos = 0;
                break;
            }
            self.pos -= 1;
            out.push(self.rows[self.pos - 1].clone());
            taken += 1;
        }
    }

    /// Land exactly on 1-based row `i` (emitting it), when it exists.
    fn land_on(&mut self, i: usize, out: &mut Vec<Row<'static>>) {
        let n = self.rows.len();
        if i >= 1 && i <= n {
            self.pos = i;
            out.push(self.rows[i - 1].clone());
        } else if i == 0 {
            self.pos = 0;
        } else {
            self.pos = n + 1;
        }
    }

    /// ABSOLUTE / RELATIVE: land on `target` (already clamped to
    /// 0..=n+1 by the caller math), emitting the row when on one.
    fn land_on_clamped(&mut self, target: usize, out: &mut Vec<Row<'static>>) {
        let n = self.rows.len();
        let t = target.min(n + 1);
        self.pos = t;
        if t >= 1 && t <= n {
            out.push(self.rows[t - 1].clone());
        }
    }
}

/// PG `ABSOLUTE k` position: k > 0 counts from the start (k = 1 is the
/// first row); k < 0 counts from the end (-1 is the last row); k = 0 is
/// before the first row. Out-of-range clamps to before-first / after-last.
fn absolute_pos(k: i64, n: usize) -> usize {
    if k > 0 {
        (k as usize).min(n + 1)
    } else if k < 0 {
        let from_end = k.unsigned_abs() as usize; // -1 → last (pos n)
        if from_end > n { 0 } else { n + 1 - from_end }
    } else {
        0
    }
}

/// PG's 34000 undefined_cursor message.
pub(crate) fn no_such_cursor(name: &str) -> EngineError {
    declaration::refused("34000", alloc::format!("cursor \"{name}\" does not exist"))
}

/// The command-tag word FETCH/MOVE report (`FETCH 3` / `MOVE 1`).
pub(crate) fn moved_count(slice: &FetchSlice) -> usize {
    slice.rows.len()
}

impl crate::Engine {
    /// Execute `DECLARE <name> … CURSOR … FOR <query>`.
    pub(crate) fn exec_declare_cursor(
        &mut self,
        name: String,
        options: &[CursorOption],
        hold: bool,
        query: spg_sql::ast::Statement,
        source: String,
    ) -> Result<crate::QueryResult, EngineError> {
        declaration::check(options, hold, &query)?;
        let scroll = declaration::scroll(options, &query);
        let created = self.clock.map(|f| f());
        if self.sess().cursors.is_empty() {
            self.sess_mut().moved_rows.clear();
        }
        // PG: DECLARE requires a transaction block (25P01), WITH HOLD aside:
        // it is held from the start when the statement is its transaction.
        //
        // v7.39 (round 321, V54) — THIS connection's block, per slot. The
        // global flag is true whenever ANY connection has one open, so a
        // client in autocommit was allowed to declare a cursor because
        // some other client happened to be inside a transaction (the same
        // global-vs-slot trap rounds 298 / 304 / 316 each fixed elsewhere).
        let in_routine = self.sess().routine_depth > 0;
        let in_block = in_routine || self.own_open_tx().is_some();
        if !in_block && !hold {
            return Err(EngineError::Unsupported(String::from(
                "DECLARE CURSOR can only be used in transaction blocks",
            )));
        }
        // a routine's cursor of no name of its own takes a number's
        let number = if name.is_empty() {
            self.sess_mut().unnamed_portals += 1;
            self.sess().unnamed_portals
        } else {
            0
        };
        let name = if number > 0 {
            unnamed_portal(number)
        } else {
            name
        };
        if in_routine && self.sess().cursors.contains_key(&name) {
            return Err(declaration::in_use(&name));
        }
        if self.sess().cursors.contains_key(&name) {
            return Err(declaration::refused(
                "42P03",
                alloc::format!("cursor \"{name}\" already exists"),
            ));
        }
        let writes = in_routine && !matches!(query, spg_sql::ast::Statement::Select(_));
        let pending = writes.then(|| (alloc::boxed::Box::new(query.clone()), reading()));
        // A scan-shaped cursor produces its rows as the client fetches
        // them. DECLARE then costs a projection build instead of the
        // whole result set: a cursor over 300k rows that the client
        // drains 1000 at a time used to cost 144 MB before the first
        // row arrived (measured, round 792).
        let (columns, rows, lazy, sources) =
            if let Some((sel, table, alias)) = self.lazy_scan_shape(&query, hold) {
                self.check_lazy(sel)?;
                let Some(t) = self.active_catalog().get(&table) else {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "relation \"{table}\" does not exist"
                    )));
                };
                let scols = t.schema().columns.clone();
                let columns = self.lazy_columns(sel, &scols, &alias)?;
                let snapshot = match self.own_open_tx() {
                    Some(tx) => self.snapshot_for_cursor(tx),
                    None => self.current_snapshot(),
                };
                let lz = LazyScan {
                    stmt: sel.clone(),
                    table,
                    alias,
                    snapshot,
                    last_rowid: None,
                    slot_hint: 0,
                    done: false,
                };
                let source = current_of::Source::scanned(self.active_catalog(), &lz.table);
                (columns, Vec::new(), Some(lz), source)
            } else if pending.is_some() {
                (Vec::new(), Vec::new(), None, Vec::new())
            } else {
                let (columns, rows, sources) = self.positioned_rows(query)?;
                (columns, rows, None, sources)
            };
        self.sess_mut().cursors.insert(
            name,
            OpenCursor {
                columns,
                rows,
                pos: 0,
                scroll,
                hold,
                held: !in_block,
                lazy,
                pending,
                sources,
                source,
                binary: options.contains(&CursorOption::Binary),
                created,
            },
        );
        Ok(crate::QueryResult::CommandOk {
            affected: usize::try_from(number).unwrap_or(0),
            modified_catalog: false,
        })
    }

    /// Execute `FETCH <direction> FROM <name>` — returns the fetched rows
    /// with the cursor's column schema.
    pub(crate) fn exec_fetch_cursor(
        &mut self,
        name: &str,
        direction: CursorDirection,
    ) -> Result<crate::QueryResult, EngineError> {
        self.cursor_produce_for(name, direction)?;
        let cur = self
            .sess_mut()
            .cursors
            .get_mut(name)
            .ok_or_else(|| no_such_cursor(name))?;
        let slice = cur.fetch(direction, name)?;
        Ok(crate::QueryResult::Rows {
            columns: cur.columns.clone(),
            rows: slice.rows.into_iter().map(|r| cur.shown(r)).collect(),
        })
    }

    pub(super) fn cursor_rows(
        &mut self,
        query: spg_sql::ast::Statement,
    ) -> Result<(Vec<ColumnSchema>, Vec<Row<'static>>), EngineError> {
        // the client reads none of them yet: FETCH judges the rows it returns
        let later = core::mem::replace(&mut self.sess_mut().reader.later, true);
        let result = self.execute_stmt_with_cancel(query, crate::CancelToken::none());
        self.sess_mut().reader.later = later;
        match result? {
            crate::QueryResult::Rows { columns, rows } => Ok((columns, rows)),
            _ => Err(EngineError::Unsupported(String::from(
                "DECLARE CURSOR requires a query that returns rows",
            ))),
        }
    }

    /// Top up a lazy cursor so `direction` is answerable, then leave it
    /// in the map for the caller's `fetch`.
    ///
    /// The cursor is taken out of the map for the duration: producing
    /// rows reads the catalog through `&self`, which cannot be borrowed
    /// while a `&mut` into `self.sess().cursors` is live. It goes back
    /// unconditionally — a cursor whose batch raised an error stays open, as it does in PG.
    fn cursor_produce_for(
        &mut self,
        name: &str,
        direction: CursorDirection,
    ) -> Result<(), EngineError> {
        let Some(mut cur) = self.sess_mut().cursors.remove(name) else {
            return Err(no_such_cursor(name));
        };
        if let Some((stmt, read)) = cur.pending.take() {
            let _read = crate::replay_mode::running_as(read);
            (cur.columns, cur.rows) = self.cursor_rows(*stmt)?;
        }
        let outcome = match cur.lazy.as_mut() {
            None => Ok(()),
            Some(lz) if lz.done => Ok(()),
            Some(lz) => match Self::lazy_need(direction, cur.pos) {
                Some(0) => Ok(()),
                need => {
                    let want = need.map(|n| n.saturating_sub(cur.rows.len()));
                    match want {
                        Some(0) => Ok(()),
                        _ => self.cursor_fill(lz, want, &mut cur.rows),
                    }
                }
            },
        };
        if cur.lazy.as_ref().is_some_and(|lz| lz.done) {
            cur.lazy = None;
        }
        self.sess_mut().cursors.insert(String::from(name), cur);
        outcome
    }

    /// Execute `MOVE <direction> FROM <name>` — same motion as FETCH, rows
    /// discarded; `affected` carries the moved count for the `MOVE n` tag.
    pub(crate) fn exec_move_cursor(
        &mut self,
        name: &str,
        direction: CursorDirection,
    ) -> Result<crate::QueryResult, EngineError> {
        self.cursor_produce_for(name, direction)?;
        let cur = self
            .sess_mut()
            .cursors
            .get_mut(name)
            .ok_or_else(|| no_such_cursor(name))?;
        let slice = cur.fetch(direction, name)?;
        Ok(crate::QueryResult::CommandOk {
            affected: moved_count(&slice),
            modified_catalog: false,
        })
    }

    /// Execute `CLOSE <name>` / `CLOSE ALL`.
    pub(crate) fn exec_close_cursor(
        &mut self,
        name: Option<&str>,
    ) -> Result<crate::QueryResult, EngineError> {
        match name {
            Some(n) => {
                if self.sess_mut().cursors.remove(n).is_none() {
                    return Err(no_such_cursor(n));
                }
            }
            None => self.sess_mut().cursors.clear(),
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
