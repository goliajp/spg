//! The changes to settings made outside a transaction block while a
//! statement runs, and where they end: the statement's end, a routine's
//! return, a COMMIT in a procedure, or a block that catches an error.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "std")]
use super::frames::FRAMES;
use crate::Engine;

/// A change to a setting while a routine or a statement outside a
/// transaction block runs, with the value it had before. Entries are only
/// ever appended, so a block's mark stays valid whatever comes after it.
pub(super) struct Change {
    pub(super) name: String,
    pub(super) before: Option<String>,
    pub(super) kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    /// a SET LOCAL outside a transaction block: put back at the end
    Local,
    /// a plain SET: kept, and over every earlier SET LOCAL of the name;
    /// `undo` when it is taken back too by an EXCEPTION block that rolls
    /// back, a failed or panicking statement, or a procedure's ROLLBACK
    /// (outside a transaction block; inside one the transaction's record
    /// of its settings owns it)
    Plain { undo: bool },
}

#[cfg(feature = "std")]
std::thread_local! {
    /// The changes made outside every routine whose SET clause names them:
    /// they last until the statement ends, as its implicit transaction does
    /// in PostgreSQL.
    pub(super) static STATEMENT_LOCALS: core::cell::RefCell<Vec<Change>> =
        const { core::cell::RefCell::new(Vec::new()) };
    /// The routine and trigger depths a WITH query's write runs at.
    static WITH_BODY: core::cell::Cell<Option<(u32, i32)>> = const { core::cell::Cell::new(None) };
}

/// Record `c` with the innermost routine running, or else the statement.
#[cfg(feature = "std")]
pub(super) fn push(c: Change) {
    FRAMES.with(|f| match f.borrow_mut().last_mut() {
        Some(top) => top.locals.push(c),
        None => STATEMENT_LOCALS.with(|s| s.borrow_mut().push(c)),
    });
}

/// Where the changes outside a transaction block stood at some point: the
/// frames running, how many the innermost had made, and how many the
/// statement had.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LocalsMark(usize, usize, usize);

pub(crate) fn locals_mark() -> LocalsMark {
    #[cfg(feature = "std")]
    return FRAMES.with(|f| {
        let f = f.borrow();
        let top = f.last().map_or(0, |t| t.locals.len());
        LocalsMark(f.len(), top, STATEMENT_LOCALS.with(|s| s.borrow().len()))
    });
    #[cfg(not(feature = "std"))]
    LocalsMark::default()
}

/// Where a statement entry found the session: a body's statement run
/// through an entry (`nested`) does not end the statement it runs in.
#[derive(Clone, Copy)]
pub(crate) struct LocalsEntry {
    mark: LocalsMark,
    with_body: Option<(u32, i32)>,
    nested: bool,
}

impl Engine {
    /// Whether a body or a routine is running: a statement entered now is
    /// part of the statement that runs it.
    fn in_body(&self) -> bool {
        self.sess().routine_depth > 0 || self.trigger_depth() > 0 || super::in_frame()
    }

    pub(crate) fn locals_entry(&self) -> LocalsEntry {
        #[cfg(feature = "std")]
        let with_body = WITH_BODY.with(core::cell::Cell::get);
        #[cfg(not(feature = "std"))]
        let with_body = None;
        LocalsEntry {
            mark: locals_mark(),
            with_body,
            nested: self.in_body(),
        }
    }

    /// The changes `cs` made are over, newest first: each SET LOCAL is put
    /// back, unless a plain SET of the name came after it.
    pub(super) fn settle(&mut self, cs: Vec<Change>) {
        let mut kept: Vec<String> = Vec::new();
        for c in cs.into_iter().rev() {
            if kept.contains(&c.name) {
                continue;
            }
            match c.kind {
                Kind::Local => self.put_back(c.name, c.before),
                Kind::Plain { .. } => kept.push(c.name),
            }
        }
    }

    /// Put back every change in `cs` that an EXCEPTION block, a failed or
    /// panicking statement or a procedure's ROLLBACK undoes, newest first.
    fn put_locals_back(&mut self, cs: Vec<Change>) {
        if cs.is_empty() {
            return;
        }
        for c in cs.into_iter().rev() {
            if c.kind != (Kind::Plain { undo: false }) {
                self.put_back(c.name, c.before);
            }
        }
        self.refresh_render_style();
    }

    /// A plain SET or RESET of `name` is about to be made: noted with the
    /// value it has now.
    pub(crate) fn note_plain_change(&self, name: &str) {
        let before = self
            .session_param(&name.to_ascii_lowercase())
            .map(String::from);
        super::note_plain(name, before, self.own_open_tx().is_none());
    }

    /// Put back the settings the statement changed with SET LOCAL outside a
    /// transaction block, now that the statement is over; one that `failed`
    /// takes back its plain SETs too, as its implicit transaction aborts. A
    /// statement a body runs through an entry of its own is not over here.
    pub(crate) fn end_statement_locals(&mut self, failed: bool) {
        #[cfg(feature = "std")]
        {
            if self.in_body() {
                return;
            }
            let cs = STATEMENT_LOCALS.with(|s| core::mem::take(&mut *s.borrow_mut()));
            self.end_locals(cs, failed);
        }
        #[cfg(not(feature = "std"))]
        let _ = failed;
    }

    /// `cs` are over: all put back when their transaction did not commit
    /// (`undo`), or else settled.
    fn end_locals(&mut self, cs: Vec<Change>, undo: bool) {
        if undo {
            self.put_locals_back(cs);
        } else if !cs.is_empty() {
            self.settle(cs);
            self.refresh_render_style();
        }
    }

    /// A COMMIT or ROLLBACK in a procedure ends the transaction its SET
    /// LOCALs were made in: every one so far is put back now, and with
    /// `undo` (a ROLLBACK, a panic) every plain SET too. `unwind` is the
    /// entry a statement panicked out of: one at the top forgets the frames
    /// too; a nested one only gives the frames entered past it to the level
    /// it was entered at, for the statement running it to end.
    pub(crate) fn end_transaction_locals(&mut self, unwind: Option<LocalsEntry>, undo: bool) {
        #[cfg(feature = "std")]
        {
            if let Some(at) = unwind.filter(|at| at.nested) {
                let depth = at.mark.0;
                FRAMES.with(|f| {
                    let mut f = f.borrow_mut();
                    let mut cs = Vec::new();
                    let from = depth.min(f.len());
                    f.drain(from..).for_each(|mut fr| cs.append(&mut fr.locals));
                    match f.last_mut() {
                        Some(top) => top.locals.append(&mut cs),
                        None => STATEMENT_LOCALS.with(|s| s.borrow_mut().append(&mut cs)),
                    }
                });
                WITH_BODY.with(|w| w.set(at.with_body));
                return;
            }
            // oldest first: the statement's, then each frame's outward in
            let mut cs = STATEMENT_LOCALS.with(|s| core::mem::take(&mut *s.borrow_mut()));
            FRAMES.with(|f| {
                let mut f = f.borrow_mut();
                f.iter_mut().for_each(|fr| cs.append(&mut fr.locals));
                if unwind.is_some() {
                    f.clear();
                }
            });
            if unwind.is_some() {
                WITH_BODY.with(|w| w.set(None));
            }
            self.end_locals(cs, undo);
        }
        #[cfg(not(feature = "std"))]
        let _ = (unwind, undo);
    }

    /// A block with an EXCEPTION clause caught an error: the changes made
    /// since `mark` outside a transaction block are taken back with the
    /// rest of its work.
    pub(crate) fn roll_locals_back(&mut self, mark: LocalsMark) {
        #[cfg(feature = "std")]
        {
            let LocalsMark(depth, top, stmt) = mark;
            let mut cs = STATEMENT_LOCALS.with(|s| {
                let mut s = s.borrow_mut();
                let at = stmt.min(s.len());
                s.split_off(at)
            });
            FRAMES.with(|f| {
                if let Some(fr) = f.borrow_mut().get_mut(depth.wrapping_sub(1)) {
                    let at = top.min(fr.locals.len());
                    cs.extend(fr.locals.split_off(at));
                }
            });
            self.put_locals_back(cs);
        }
        #[cfg(not(feature = "std"))]
        let _ = mark;
    }

    /// Run `f`, a write that is a WITH query: what follows it in the
    /// statement reads its result after its AFTER row triggers ran.
    pub(crate) fn as_with_body<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        #[cfg(feature = "std")]
        let here = (self.sess().routine_depth, self.trigger_depth());
        #[cfg(feature = "std")]
        let was = WITH_BODY.with(|w| w.replace(Some(here)));
        let out = f(self);
        #[cfg(feature = "std")]
        WITH_BODY.with(|w| w.set(was));
        out
    }

    /// A write's key actions and AFTER row triggers are done. Where the
    /// statement still reads after them (`reads_on`, or a WITH query's
    /// write), the SET LOCALs they made since `mark` end here, but for one
    /// a plain SET of the name came after.
    pub(crate) fn end_after_part(&mut self, mark: LocalsMark, reads_on: bool) {
        #[cfg(feature = "std")]
        {
            let here = (self.sess().routine_depth, self.trigger_depth());
            if !reads_on && WITH_BODY.with(core::cell::Cell::get) != Some(here) {
                return;
            }
            let LocalsMark(depth, top, stmt) = mark;
            let mut gone = Vec::new();
            let mut sift = |v: &mut Vec<Change>, at: usize| {
                let tail = v.split_off(at.min(v.len()));
                let stays = |i: usize, c: &Change| {
                    c.kind != Kind::Local
                        || (tail[i + 1..].iter()).any(|l| l.kind != Kind::Local && l.name == c.name)
                };
                let keep: Vec<bool> = tail.iter().enumerate().map(|(i, c)| stays(i, c)).collect();
                for (c, k) in tail.into_iter().zip(keep) {
                    if k { v.push(c) } else { gone.push(c) }
                }
            };
            STATEMENT_LOCALS.with(|s| sift(&mut s.borrow_mut(), stmt));
            FRAMES.with(|f| {
                if let Some(fr) = f.borrow_mut().get_mut(depth.wrapping_sub(1)) {
                    sift(&mut fr.locals, top);
                }
            });
            self.put_locals_back(gone);
        }
        #[cfg(not(feature = "std"))]
        let _ = (mark, reads_on);
    }
}
