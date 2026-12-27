//! `nextval` and `currval` evaluated row by row, where each call stands, as on PostgreSQL 18.6:
//! each named sequence is checked and copied for the thread before the statement, each call drawn
//! from the copy, and the sequences moved back at the end.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{SequenceDef, StorageError};

mod named;
use named::seed;
pub(crate) use named::{copy_again, held_key, names_sequences, open, refusal};

#[cfg(not(feature = "std"))]
use crate::sync::Lock;

pub(crate) const NEXTVAL_DRAW: &str = "__nextval_draw";
pub(crate) const CURRVAL_DRAW: &str = "__currval_draw";
pub(crate) const LASTVAL_DRAW: &str = "__lastval_draw";
pub(crate) const SETVAL_DRAW: &str = "__setval_draw";

pub(crate) struct Slot {
    pub(crate) def: SequenceDef,
    /// The sequence's OID when the statement took it: a rename or a drop
    /// a failed block undoes leaves the key naming nothing.
    oid: Option<u32>,
    /// The value this statement last took, if it took one.
    pub(crate) drawn: Option<i64>,
    /// The session's `currval` when the statement began.
    session_currval: Option<i64>,
    /// When this slot last drew, relative to the others, for `lastval`.
    pub(crate) order: u64,
    /// `nextval` or `setval` moved it.
    touched: bool,
    /// The sequence was renamed away from the key: the name draws nothing.
    gone: bool,
}

pub(crate) struct Draws {
    slots: BTreeMap<String, Slot>,
    /// The key each name a routine's body writes a sequence as is held under.
    written: BTreeMap<String, String>,
    /// Why a call (`nextval:s`) was left unheld: its SQLSTATE and message.
    refused: BTreeMap<String, (String, String)>,
    /// A statement that can write the sequences back is running.
    open: bool,
    clock: u64,
    /// The session's `lastval` when the statement began.
    session_lastval: Option<i64>,
}

impl Draws {
    const fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            written: BTreeMap::new(),
            refused: BTreeMap::new(),
            open: false,
            clock: 0,
            session_lastval: None,
        }
    }
}

// per thread, where the value dispatch runs: one map per process would be
// shared by every embedded engine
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
    with(|d| {
        *d = Draws::new();
        d.open = true;
    });
}

/// Does this statement hold a copy of `key`?
pub(crate) fn holds(key: &str) -> bool {
    with(|d| d.slots.contains_key(key))
}

/// Replace the copy with the sequence as the engine moved it by another road.
pub(crate) fn refresh(key: &str, def: &SequenceDef) {
    with(|d| {
        if let Some(slot) = d.slots.get_mut(key) {
            slot.def = def.clone();
        }
    });
}

/// [`refresh`] for the sequence of this OID, whatever name it is held under.
pub(crate) fn refresh_oid(oid: u32, def: &SequenceDef) {
    with(|d| {
        for slot in d.slots.values_mut().filter(|s| s.oid == Some(oid)) {
            slot.def = def.clone();
        }
    });
}

/// Where the copy held under `key` stands, and whether it gave that number
/// out; none when the name is another sequence's now, not that of `oid`.
pub(crate) fn position(key: &str, oid: Option<u32>) -> Option<(i64, bool)> {
    with(|d| {
        let slot = (d.slots.get(key)).filter(|s| !s.gone && s.oid == oid)?;
        Some((slot.def.last_value, slot.def.is_called))
    })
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

/// `setval(key, value, is_called)`, with `is_called` also `currval`'s and `lastval`'s.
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

/// Where the sequences drawn so far stand, by OID.
pub(crate) fn drawn_by_oid() -> Vec<(u32, i64)> {
    with(|d| {
        (d.slots.values())
            .filter(|s| s.touched && s.def.is_called)
            .filter_map(|s| Some((s.oid?, s.def.last_value)))
            .collect()
    })
}

mod defaults;
mod from_calls;
mod through_calls;
pub(crate) use defaults::rewrite_to_draws;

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

fn mark_expr(
    e: &mut Expr,
    found: &RefCell<Vec<(Op, String)>>,
    cat: &spg_storage::Catalog,
) -> Result<(), crate::EngineError> {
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
                    let key = crate::sequence::names::sequence_written_in(cat, &text);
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
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| mark_expr(inner, found, cat))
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
            named::name_draw_columns(s);
        }
        let found = RefCell::new(Vec::new());
        let cat = self.active_catalog();
        let mut on_expr = |e: &mut Expr| mark_expr(e, &found, cat);
        match stmt {
            Statement::Select(s) => from_calls::mark_select(s, &mut on_expr, &found, cat)?,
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
        self.hold_default_sequences(stmt)?;
        for (op, key) in found.into_inner() {
            // `lastval()` names no sequence: it takes the session's.
            if matches!(op, Op::Last) {
                seed_lastval(self.session_lastval());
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
        if matches!(op, Op::Next | Op::Set) && self.transaction_read_only() {
            return Err(crate::EngineError::Unsupported(alloc::format!(
                "cannot execute {verb}() in a read-only transaction"
            )));
        }
        self.ensure_implicit_sequence(key);
        let def = match self.shared_sequence_key(key) {
            Some(at) => self.world.catalog.sequence(&at).cloned(),
            None => self.active_catalog().sequence(key).cloned(),
        };
        let Some(def) = def else {
            // a release before 9.2.0 looked it up where a row drew from it
            if crate::replay_mode::older_release() {
                return Ok(());
            }
            return Err(crate::EngineError::Storage(StorageError::TableNotFound {
                name: String::from(spg_sql::namespace::bare_of(key)),
            }));
        };
        self.acl_require_sequence(key, wanted)?;
        let session = self.session_currval(key);
        seed(key, self.sequence_oid(key), def, session);
        Ok(())
    }

    /// Hold `key`, which more than one column's default draws from.
    pub(crate) fn hold_counter(&self, key: &str) {
        if let Some(def) = self.live_sequence(key) {
            seed(key, self.sequence_oid(key), def, self.session_currval(key));
        }
    }

    /// Where the sequences a statement drew now stand, in the committed
    /// catalog (a rollback does not take a draw back) unless the
    /// transaction made the sequence.
    fn store_drawn(&mut self, key: &str, def: &SequenceDef) {
        let target = if let Some(at) = self.shared_sequence_key(key) {
            self.counters_moved = true;
            self.world.catalog.sequence_mut(&at)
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
                self.note_currval(&key, v);
            }
            if last.as_ref().is_none_or(|(o, _)| slot.order > *o) {
                last = Some((slot.order, key));
            }
        }
        if let Some((_, key)) = last {
            self.note_last_drawn(&key);
        }
    }
}
