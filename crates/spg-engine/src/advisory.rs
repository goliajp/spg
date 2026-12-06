//! Advisory locks, held across sessions: the purpose of one is to be seen
//! by another connection. A session may take a key it already holds; a
//! session-level hold lasts until it is released or the session ends, a
//! transaction-level one until the transaction ends. A blocking request on
//! a key another session holds gives back what the statement took so far
//! and asks the host to wait and run it again. A key is taken in one of two
//! modes: any number of sessions may share it, one may hold it exclusively,
//! and a session's own holds never conflict.

#[cfg(feature = "std")]
extern crate std;

use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::EvalError;
use crate::{Engine, EngineError};

/// A lock's key: PostgreSQL keeps a bigint key and a pair of integers
/// apart, and MySQL's named locks are their own space.
pub(crate) type AdvisoryKey = (u8, i64);

const BIGINT: u8 = 1;
const PAIR: u8 = 2;
pub(crate) const MYSQL: u8 = 3;

/// One session's holds of a key: how many at each level, in each mode.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Hold {
    pub(crate) owner: u32,
    session: u32,
    xact: u32,
    session_shared: u32,
    xact_shared: u32,
}

impl Hold {
    fn exclusive(&self) -> bool {
        self.session + self.xact > 0
    }

    fn shared(&self) -> bool {
        self.session_shared + self.xact_shared > 0
    }

    fn empty(&self) -> bool {
        !self.exclusive() && !self.shared()
    }

    fn count(&mut self, xact: bool, shared: bool) -> &mut u32 {
        match (xact, shared) {
            (false, false) => &mut self.session,
            (true, false) => &mut self.xact,
            (false, true) => &mut self.session_shared,
            (true, true) => &mut self.xact_shared,
        }
    }
}

/// Every session's holds of each key.
pub(crate) type Holds = alloc::collections::BTreeMap<AdvisoryKey, Vec<Hold>>;

/// A statement's take: the key, at which level, in which mode.
type Taken = (AdvisoryKey, bool, bool);

#[cfg(feature = "std")]
std::thread_local! {
    /// The keys the running statement has taken, at which level.
    static TAKEN: core::cell::RefCell<Vec<Taken>> =
        const { core::cell::RefCell::new(Vec::new()) };
}

#[cfg(not(feature = "std"))]
static TAKEN: crate::sync::Lock<Vec<Taken>> = crate::sync::Lock::new(Vec::new());

/// A statement begins: nothing taken yet.
pub(crate) fn begin_statement() {
    #[cfg(feature = "std")]
    TAKEN.with(|t| t.borrow_mut().clear());
    #[cfg(not(feature = "std"))]
    TAKEN.lock().clear();
}

fn note_taken(taken: Taken) {
    #[cfg(feature = "std")]
    TAKEN.with(|t| t.borrow_mut().push(taken));
    #[cfg(not(feature = "std"))]
    TAKEN.lock().push(taken);
}

fn drain_taken() -> Vec<Taken> {
    #[cfg(feature = "std")]
    return TAKEN.with(|t| core::mem::take(&mut *t.borrow_mut()));
    #[cfg(not(feature = "std"))]
    return core::mem::take(&mut *TAKEN.lock());
}

fn took_xact_lock() -> bool {
    #[cfg(feature = "std")]
    return TAKEN.with(|t| t.borrow().iter().any(|&(_, xact, _)| xact));
    #[cfg(not(feature = "std"))]
    return TAKEN.lock().iter().any(|&(_, xact, _)| xact);
}

impl Engine {
    /// Take `key` for this session; `false` when another session's hold
    /// conflicts: any, for an exclusive take, an exclusive one for a shared.
    pub(crate) fn advisory_take(&self, key: AdvisoryKey, xact: bool, shared: bool) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let holds = held.entry(key).or_default();
        let blocked = holds
            .iter()
            .any(|h| h.owner != me && (h.exclusive() || !shared && h.shared()));
        if blocked {
            if holds.is_empty() {
                held.remove(&key);
            }
            return false;
        }
        let i = match holds.iter().position(|h| h.owner == me) {
            Some(i) => i,
            None => {
                holds.push(Hold {
                    owner: me,
                    ..Hold::default()
                });
                holds.len() - 1
            }
        };
        *holds[i].count(xact, shared) += 1;
        true
    }

    pub(crate) fn mysql_advisory_take(
        &self,
        key: AdvisoryKey,
        seconds: i64,
    ) -> Result<Value<'static>, EngineError> {
        #[cfg(feature = "std")]
        if crate::lock_waits::mysql::expired(key, seconds) {
            return Ok(Value::Int(0));
        }
        if self.advisory_take(key, false, false) {
            note_taken((key, false, false));
            return Ok(Value::Int(1));
        }
        #[cfg(feature = "std")]
        if crate::lock_waits::mysql::should_wait(key, seconds) {
            self.advisory_give_back_statement();
            return Err(self.advisory_wait(key, false).into());
        }
        Ok(Value::Int(0))
    }

    /// Release one session-level hold of `key` in its mode; `false`, with
    /// PG's warning, when this session holds none.
    pub(crate) fn advisory_release(&self, key: AdvisoryKey, shared: bool) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let released = held.get_mut(&key).is_some_and(|holds| {
            let Some(h) = holds.iter_mut().find(|h| h.owner == me) else {
                return false;
            };
            let n = h.count(false, shared);
            if *n == 0 {
                return false;
            }
            *n -= 1;
            holds.retain(|h| !h.empty());
            true
        });
        if held.get(&key).is_some_and(Vec::is_empty) {
            held.remove(&key);
        }
        drop(held);
        crate::lock_waits::note_release_if(released);
        if !released {
            let mode = if shared { "ShareLock" } else { "ExclusiveLock" };
            self.eval_notices.lock().push((
                crate::NoticeSeverity::Warning,
                alloc::format!("you don't own a lock of type {mode}"),
            ));
        }
        released
    }

    /// Drop this session's holds that `keep` rejects (after clearing what
    /// it gives up); waiters are woken only when a hold changed its modes.
    fn advisory_drop(&self, keep: impl Fn(&AdvisoryKey, &mut Hold) -> bool) {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let mut freed = false;
        for (k, holds) in held.iter_mut() {
            holds.retain_mut(|h| {
                if h.owner != me {
                    return true;
                }
                let modes = (h.exclusive(), h.shared());
                let kept = keep(k, h);
                freed |= modes != (h.exclusive(), h.shared());
                kept
            });
        }
        held.retain(|_, holds| !holds.is_empty());
        crate::lock_waits::note_release_if(freed);
    }

    /// Session `id` ended: every hold it had goes.
    pub(crate) fn release_advisory_of(&self, id: u32) {
        let mut held = self.shared.advisory_locks.lock();
        let mut freed = false;
        for holds in held.values_mut() {
            let n = holds.len();
            holds.retain(|h| h.owner != id);
            freed |= holds.len() != n;
        }
        held.retain(|_, holds| !holds.is_empty());
        crate::lock_waits::note_release_if(freed);
    }

    /// `pg_advisory_unlock_all()`: every session-level hold of this session.
    pub(crate) fn advisory_release_all(&self) {
        self.advisory_drop(|k, h| {
            if k.0 == MYSQL {
                return true;
            }
            h.session = 0;
            h.session_shared = 0;
            !h.empty()
        });
    }

    /// The transaction (or the statement outside one) ended: its transaction-level holds go.
    pub(crate) fn advisory_end_transaction(&self) {
        self.advisory_drop(|_, h| {
            h.xact = 0;
            h.xact_shared = 0;
            !h.empty()
        });
    }

    /// An attempt at a statement ended in `r`: one that will be run again
    /// gives back what it took, as the run that answers takes it anew.
    pub(crate) fn advisory_after_attempt<T>(&self, r: &Result<T, EngineError>, streamed: bool) {
        let again = |e: &EngineError| {
            matches!(
                e,
                EngineError::WriteRequired
                    | EngineError::NeedsWriteSection
                    | EngineError::LockWouldBlock
                    | EngineError::DeferrableWouldBlock
                    | EngineError::Eval(EvalError::WritingCall { .. })
            ) || streamed && Engine::streamed_error_runs_again(e)
        };
        if let Err(e) = r
            && again(e)
        {
            self.advisory_give_back_statement();
        }
        self.xact_statement_ended();
    }

    /// Implicit transactions on the read path can acquire advisory locks through a function.
    pub(crate) fn advisory_after_read_attempt<T>(
        &self,
        r: &Result<T, EngineError>,
        streamed: bool,
    ) {
        self.advisory_after_attempt(r, streamed);
        if self.part_of.is_none() && !self.locks_in_tx() && took_xact_lock() {
            self.advisory_end_transaction();
        }
    }

    /// Whether the host runs a streamed SELECT's error again on the
    /// canonical path: the read path answers less, except a data exception,
    /// which the statement's own values raised, and a cancel or timeout,
    /// which has fired and would not stop the second run.
    #[must_use]
    pub fn streamed_error_runs_again(e: &EngineError) -> bool {
        let code = crate::sqlstate::error_to_wire(e).0;
        !code.starts_with("22") && code != "57014"
    }

    /// A blocking request has to wait: what the statement took goes back, its scans too.
    fn advisory_give_back_statement(&self) {
        let _ = spg_storage::take_scan_tally();
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let mut freed = false;
        for (key, xact, shared) in drain_taken() {
            if let Some(holds) = held.get_mut(&key) {
                if let Some(h) = holds.iter_mut().find(|h| h.owner == me) {
                    let n = h.count(xact, shared);
                    freed |= *n > 0;
                    *n = n.saturating_sub(1);
                }
                holds.retain(|h| !h.empty());
                if holds.is_empty() {
                    held.remove(&key);
                }
            }
        }
        crate::lock_waits::note_release_if(freed);
    }

    /// A blocking take of `key` has to wait: its wait joins the wait-for
    /// graph every lock wait is in, and where that closes a cycle, the
    /// session of the cycle that has waited longest gives up with 40P01,
    /// as PostgreSQL's, whose deadlock timeout runs out first, does.
    fn advisory_wait(&self, key: AdvisoryKey, shared: bool) -> EvalError {
        let me = self.session_id();
        let holders: Vec<u32> = (self.shared.advisory_locks.lock().get(&key))
            .map(|holds| {
                (holds.iter())
                    .filter(|h| h.owner != me && (h.exclusive() || !shared && h.shared()))
                    .map(|h| h.owner)
                    .collect()
            })
            .unwrap_or_default();
        let noted = self.shared.waits.lock().get(&me).map(|w| w.node);
        // taken outside the waits table: making an identity locks others
        let node = noted.unwrap_or_else(|| self.lock_version());
        let (since, blockers) = {
            let waits = self.shared.waits.lock();
            let since = waits.get(&me).map(|w| (w.since_us, w.node));
            let blockers: Vec<(u64, (Option<i64>, u64))> = (holders.iter())
                .filter_map(|s| waits.get(s).map(|w| (w.node, (w.since_us, w.node))))
                .collect();
            (since, blockers)
        };
        let nodes: Vec<u64> = blockers.iter().map(|(n, _)| *n).collect();
        let outcome = self.shared.locks.lock().wait_on_locks(node, &nodes);
        if matches!(outcome, crate::locks::LockOutcome::Deadlock { .. }) {
            // the earliest wait start, the older identity where none is known
            let started = |(at, n): (Option<i64>, u64)| (at.unwrap_or(i64::MAX), n);
            let mine = since.map_or((i64::MAX, node), started);
            if blockers.iter().all(|(_, w)| mine <= started(*w)) {
                self.shared.locks.lock().clear_wait(node);
                return EvalError::Raised {
                    sqlstate: alloc::borrow::Cow::Borrowed("40P01"),
                    message: alloc::string::String::from("deadlock detected"),
                };
            }
        }
        self.note_locking_read_wait(&nodes, None, node);
        EvalError::LockWouldBlock
    }

    /// Who holds `key`, any session (MySQL's named locks have one holder).
    pub(crate) fn advisory_holder(&self, key: AdvisoryKey) -> Option<u32> {
        let held = self.shared.advisory_locks.lock();
        held.get(&key)
            .and_then(|holds| holds.first())
            .map(|h| h.owner)
    }

    /// MySQL's `RELEASE_ALL_LOCKS()`: how many holds of its named locks this session gave back.
    pub(crate) fn advisory_release_all_named(&self) -> i32 {
        let me = self.session_id();
        let mut n: i32 = 0;
        let mut held = self.shared.advisory_locks.lock();
        for (_, holds) in held.iter_mut().filter(|(k, _)| k.0 == MYSQL) {
            holds.retain(|h| {
                if h.owner == me {
                    n = n.saturating_add(i32::try_from(h.session).unwrap_or(i32::MAX));
                    return false;
                }
                true
            });
        }
        held.retain(|_, holds| !holds.is_empty());
        crate::lock_waits::note_release_if(n > 0);
        n
    }

    /// Every hold, for `pg_locks`: (key, holding session, shared), a
    /// session holding a key in both modes listed in each.
    pub(crate) fn advisory_holds(&self) -> Vec<(AdvisoryKey, u32, bool)> {
        let held = self.shared.advisory_locks.lock();
        let mut out = Vec::new();
        for (k, holds) in held.iter().filter(|(k, _)| k.0 != MYSQL) {
            for h in holds {
                if h.exclusive() {
                    out.push((*k, h.owner, false));
                }
                if h.shared() {
                    out.push((*k, h.owner, true));
                }
            }
        }
        out
    }
}

/// The key of a call's arguments; `None` for a NULL one.
fn key_of(args: &[Value<'_>]) -> Option<AdvisoryKey> {
    let int = |v: &Value<'_>| match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        _ => None,
    };
    match args {
        [k] => Some((BIGINT, int(k)?)),
        [a, b] => Some((PAIR, (int(a)? << 32) | (int(b)? & 0xFFFF_FFFF))),
        _ => None,
    }
}

/// A PostgreSQL advisory-lock function, `None` for any other name.
pub(crate) fn call(
    name: &str,
    args: &[Value<'_>],
    engine: &Engine,
) -> Option<Result<Value<'static>, EvalError>> {
    let xact = name.contains("_xact_");
    let blocking = matches!(
        name,
        "pg_advisory_lock"
            | "pg_advisory_xact_lock"
            | "pg_advisory_lock_shared"
            | "pg_advisory_xact_lock_shared"
    );
    let trying = name.starts_with("pg_try_advisory_");
    let unlock = matches!(name, "pg_advisory_unlock" | "pg_advisory_unlock_shared");
    let shared = name.ends_with("_shared");
    if name == "pg_advisory_unlock_all" {
        engine.advisory_release_all();
        return Some(Ok(Value::Void));
    }
    if !(blocking || trying || unlock) {
        return None;
    }
    let Some(key) = key_of(args) else {
        return Some(Ok(Value::Null));
    };
    if unlock {
        return Some(Ok(Value::Bool(engine.advisory_release(key, shared))));
    }
    let got = engine.advisory_take(key, xact, shared);
    if got {
        note_taken((key, xact, shared));
    }
    Some(match (got, blocking) {
        (true, true) => Ok(Value::Void),
        (got, false) => Ok(Value::Bool(got)),
        (false, true) => {
            engine.advisory_give_back_statement();
            Err(engine.advisory_wait(key, shared))
        }
    })
}
