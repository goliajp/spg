//! `nextval` and `currval` evaluated row by row.
//!
//! They were folded to a constant before the statement ran, once per
//! statement, so `SELECT nextval('s') FROM generate_series(1, 3)` answered
//! 1, 1, 1 and `UPDATE t SET id = nextval('s')` gave every row the same
//! id; inside `INSERT … SELECT` and a CTE they were not folded at all and
//! the statement failed. PostgreSQL 18.6 evaluates each call where it
//! stands.
//!
//! The engine still checks each named sequence before the statement runs
//! (the privilege, a read-only transaction, the sequence existing) and
//! puts a copy of it here, for the thread running the statement, then rewrites the
//! call to a draw from that copy. The value dispatch, which has no engine
//! to reach, steps the copy; when the statement ends the engine moves the
//! sequences to where the copies stopped.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{SequenceDef, StorageError};

#[cfg(not(feature = "std"))]
use crate::sync::Lock;

pub(crate) const NEXTVAL_DRAW: &str = "__nextval_draw";
pub(crate) const CURRVAL_DRAW: &str = "__currval_draw";
pub(crate) const LASTVAL_DRAW: &str = "__lastval_draw";
pub(crate) const SETVAL_DRAW: &str = "__setval_draw";

pub(crate) struct Slot {
    pub(crate) def: SequenceDef,
    /// The value this statement last took, if it took one.
    pub(crate) drawn: Option<i64>,
    /// The session's `currval` when the statement began.
    session_currval: Option<i64>,
    /// When this slot last drew, relative to the others: `lastval` is the
    /// sequence drawn last.
    pub(crate) order: u64,
    /// `nextval` or `setval` moved it.
    touched: bool,
}

pub(crate) struct Draws {
    slots: BTreeMap<String, Slot>,
    clock: u64,
    /// The session's `lastval` when the statement began.
    session_lastval: Option<i64>,
}

impl Draws {
    const fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            clock: 0,
            session_lastval: None,
        }
    }
}

// Kept for the thread running the statement: the value dispatch runs
// there, and the parallel paths never evaluate a sequence call. A
// process-wide map keyed by connection would put every embedded engine
// of a process under one key.
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
std::thread_local! {
    static ACTIVE: core::cell::RefCell<Draws> = const { core::cell::RefCell::new(Draws::new()) };
}

#[cfg(feature = "std")]
fn with<R>(f: impl FnOnce(&mut Draws) -> R) -> R {
    ACTIVE.with(|a| f(&mut a.borrow_mut()))
}

#[cfg(not(feature = "std"))]
static ACTIVE: Lock<Draws> = Lock::new(Draws::new());

#[cfg(not(feature = "std"))]
fn with<R>(f: impl FnOnce(&mut Draws) -> R) -> R {
    f(&mut ACTIVE.lock())
}

/// Whatever a statement that ended without handing back left behind.
pub(crate) fn clear() {
    with(|d| *d = Draws::new());
}

/// Hold `def` for this statement, unless it already is.
pub(crate) fn seed(key: &str, def: SequenceDef, session_currval: Option<i64>) {
    with(|d| {
        d.slots.entry(String::from(key)).or_insert(Slot {
            def,
            drawn: None,
            session_currval,
            order: 0,
            touched: false,
        });
    });
}

/// Does this statement hold a copy of `key`?
pub(crate) fn holds(key: &str) -> bool {
    with(|d| d.slots.contains_key(key))
}

/// Replace the copy with the sequence as it now stands, after the engine
/// moved it by another road.
pub(crate) fn refresh(key: &str, def: SequenceDef) {
    with(|d| {
        if let Some(slot) = d.slots.get_mut(key) {
            slot.def = def;
        }
    });
}

/// `nextval(key)`.
pub(crate) fn draw(key: &str) -> Result<i64, StorageError> {
    with(|d| {
        d.clock += 1;
        let clock = d.clock;
        let name = String::from(spg_sql::namespace::bare_of(key));
        let Some(slot) = d.slots.get_mut(key) else {
            return Err(StorageError::TableNotFound { name });
        };
        let v = slot.def.advance(&name)?;
        slot.drawn = Some(v);
        slot.order = clock;
        slot.touched = true;
        Ok(v)
    })
}

/// `setval(key, value, is_called)`. With `is_called` it is also what
/// `currval` and `lastval` answer, as PostgreSQL 18.6 does.
pub(crate) fn set(key: &str, value: i64, is_called: bool) -> Result<i64, StorageError> {
    with(|d| {
        d.clock += 1;
        let clock = d.clock;
        let name = String::from(spg_sql::namespace::bare_of(key));
        let Some(slot) = d.slots.get_mut(key) else {
            return Err(StorageError::TableNotFound { name });
        };
        slot.def.set(&name, value, is_called)?;
        slot.touched = true;
        if is_called {
            slot.drawn = Some(value);
            slot.order = clock;
        }
        Ok(value)
    })
}

/// `currval(key)`: this statement's latest value, else the session's.
pub(crate) fn current(key: &str) -> Option<i64> {
    with(|d| d.slots.get(key).and_then(|s| s.drawn.or(s.session_currval)))
}

/// Remember the session's `lastval` for a `lastval()` in this statement.
pub(crate) fn seed_lastval(v: Option<i64>) {
    with(|d| d.session_lastval = v);
}

/// `lastval()`: the value this statement took last, else the session's.
pub(crate) fn last() -> Option<i64> {
    with(|d| {
        d.slots
            .values()
            .filter(|s| s.drawn.is_some())
            .max_by_key(|s| s.order)
            .and_then(|s| s.drawn)
            .or(d.session_lastval)
    })
}

/// The sequences this statement moved, taken back by the engine.
pub(crate) fn take() -> Vec<(String, Slot)> {
    with(|d| {
        core::mem::replace(d, Draws::new())
            .slots
            .into_iter()
            .filter(|(_, s)| s.touched)
            .collect()
    })
}

/// The sequences drawn so far, left in place: the engine writes them out
/// before a road that reads the catalog's counter directly.
pub(crate) fn drawn_so_far() -> Vec<(String, SequenceDef)> {
    with(|d| {
        d.slots
            .iter()
            .filter(|(_, s)| s.touched)
            .map(|(k, s)| (k.clone(), s.def.clone()))
            .collect()
    })
}

use core::cell::RefCell;
use spg_sql::ast::{Expr, Literal, Statement};

/// Rewrite every `nextval('s')` / `currval('s')` in `e` (subqueries
/// included) to a draw, recording `(is_nextval, key)`.
#[derive(Clone, Copy)]
enum Op {
    Next,
    Curr,
    Set,
    Last,
}

fn mark_expr(e: &mut Expr, found: &RefCell<Vec<(Op, String)>>) -> Result<(), crate::EngineError> {
    e.for_each_node_mut(
        &mut |node| {
            if let Expr::FunctionCall { name, args, .. } = node {
                let bare = spg_sql::namespace::bare_of(name);
                if bare.eq_ignore_ascii_case("lastval") && args.is_empty() {
                    *name = String::from(LASTVAL_DRAW);
                    found.borrow_mut().push((Op::Last, String::new()));
                    return Ok(());
                }
                let op = if bare.eq_ignore_ascii_case("nextval") && args.len() == 1 {
                    Op::Next
                } else if bare.eq_ignore_ascii_case("currval") && args.len() == 1 {
                    Op::Curr
                } else if bare.eq_ignore_ascii_case("setval") && matches!(args.len(), 2 | 3) {
                    Op::Set
                } else {
                    return Ok(());
                };
                if let Some(text) = literal_name(&args[0]) {
                    let key = spg_sql::namespace::key_from_text(&text);
                    *name = String::from(match op {
                        Op::Next => NEXTVAL_DRAW,
                        Op::Curr => CURRVAL_DRAW,
                        _ => SETVAL_DRAW,
                    });
                    args[0] = Expr::Literal(Literal::String(key.clone()));
                    found.borrow_mut().push((op, key));
                }
            }
            Ok(())
        },
        &mut |sub| {
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| mark_expr(inner, found))
        },
    )
}

/// `'s'` or `'s'::regclass`.
fn literal_name(e: &Expr) -> Option<String> {
    match e {
        Expr::Literal(Literal::String(s)) => Some(s.clone()),
        Expr::Cast { expr, .. } => match expr.as_ref() {
            Expr::Literal(Literal::String(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

impl crate::Engine {
    /// The calls evaluated row by row become draws. VALUES rows are not
    /// touched: they are folded to literals, one call to one value.
    pub(crate) fn mark_sequence_draws(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<(), crate::EngineError> {
        use crate::substitute as w;
        if let Statement::Select(s) = stmt {
            name_draw_columns(s);
        }
        let found = RefCell::new(Vec::new());
        let mut on_expr = |e: &mut Expr| mark_expr(e, &found);
        match stmt {
            Statement::Select(s) => w::walk_select_exprs_mut(s, &mut on_expr)?,
            Statement::Insert(i) => {
                let rows = core::mem::take(&mut i.rows);
                let walked = w::walk_insert_exprs_mut(i, &mut on_expr);
                i.rows = rows;
                walked?;
            }
            Statement::Update(u) => w::walk_update_exprs_mut(u, &mut on_expr)?,
            Statement::Delete(d) => w::walk_delete_exprs_mut(d, &mut on_expr)?,
            Statement::Merge(m) => w::walk_merge_exprs_mut(m, &mut on_expr)?,
            _ => {}
        }
        for (op, key) in found.into_inner() {
            // `lastval()` names no sequence: it takes the session's.
            if matches!(op, Op::Last) {
                let last = self
                    .sess()
                    .last_sequence_used
                    .as_ref()
                    .and_then(|k| self.sess().seq_currvals.get(k).copied());
                seed_lastval(last);
                continue;
            }
            self.hold_sequence_for_draws(op, &key)?;
        }
        Ok(())
    }

    /// What `nextval` / `currval` check before handing a value out, done
    /// once, and the sequence copied for the draws.
    fn hold_sequence_for_draws(&mut self, op: Op, key: &str) -> Result<(), crate::EngineError> {
        use spg_storage::priv_bits as pb;
        let (verb, wanted) = match op {
            Op::Next => ("nextval", pb::USAGE | pb::UPDATE),
            Op::Set => ("setval", pb::UPDATE),
            _ => ("currval", pb::USAGE | pb::SELECT),
        };
        if matches!(op, Op::Next | Op::Set)
            && self.sess().current_tx_read_only
            && self
                .current_tx
                .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            return Err(crate::EngineError::Unsupported(alloc::format!(
                "cannot execute {verb}() in a read-only transaction"
            )));
        }
        self.ensure_implicit_sequence(key);
        let shared = self.world.catalog.has_sequence(key);
        let def = if shared {
            self.world.catalog.sequence(key).cloned()
        } else {
            self.active_catalog().sequence(key).cloned()
        };
        let Some(def) = def else {
            return Err(crate::EngineError::Storage(StorageError::TableNotFound {
                name: String::from(spg_sql::namespace::bare_of(key)),
            }));
        };
        self.acl_require_sequence(key, wanted)?;
        let session = self.sess().seq_currvals.get(key).copied();
        seed(key, def, session);
        Ok(())
    }

    /// Where the sequences a statement drew now stand, written where
    /// `nextval` always writes: the committed catalog, which a rollback
    /// does not take back, unless the transaction made the sequence.
    fn store_drawn(&mut self, key: &str, def: &SequenceDef) {
        let target = if self.world.catalog.has_sequence(key) {
            self.world.catalog.sequence_mut(key)
        } else {
            self.active_catalog_mut().sequence_mut(key)
        };
        if let Some(seq) = target {
            seq.last_value = def.last_value;
            seq.is_called = def.is_called;
        }
    }

    /// Before a road that reads a sequence straight from the catalog.
    pub(crate) fn write_out_draws(&mut self) {
        for (key, def) in drawn_so_far() {
            self.store_drawn(&key, &def);
        }
    }

    /// After the statement, whether it succeeded or not: a value handed
    /// out is not handed out again.
    pub(crate) fn finish_draws(&mut self) {
        let mut last: Option<(u64, String)> = None;
        for (key, slot) in take() {
            self.store_drawn(&key, &slot.def);
            if let Some(v) = slot.drawn {
                self.sess_mut().seq_currvals.insert(key.clone(), v);
            }
            if last.as_ref().is_none_or(|(o, _)| slot.order > *o) {
                last = Some((slot.order, key));
            }
        }
        if let Some((_, key)) = last {
            self.sess_mut().last_sequence_used = Some(key);
        }
    }
}

/// `SELECT nextval('s')` names its column `nextval`, as PostgreSQL does
/// (and `setval`, `currval`, `lastval` likewise);
/// the rewritten call would otherwise name it after the draw.
fn name_draw_columns(s: &mut spg_sql::ast::SelectStatement) {
    for item in &mut s.items {
        if let spg_sql::ast::SelectItem::Expr { expr, alias } = item
            && alias.is_none()
            && let Some(n) = spg_sql::ast::figure_column_name(expr)
            && ["nextval", "currval", "setval", "lastval"]
                .iter()
                .any(|f| n.eq_ignore_ascii_case(f))
        {
            *alias = Some(n);
        }
    }
}
