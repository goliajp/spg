//! Advisory locks, held across sessions: the purpose of one is to be seen
//! by another connection. A session may take a key it already holds; a
//! session-level hold lasts until it is released or the session ends, a
//! transaction-level one until the transaction ends. A blocking request on
//! a key another session holds gives back what the statement took so far
//! and asks the host to wait and run it again.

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

/// Who holds a key, and how many times at each level.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hold {
    pub(crate) owner: u32,
    session: u32,
    xact: u32,
}

#[cfg(feature = "std")]
std::thread_local! {
    /// The keys the running statement has taken, at which level.
    static TAKEN: core::cell::RefCell<Vec<(AdvisoryKey, bool)>> =
        const { core::cell::RefCell::new(Vec::new()) };
}

#[cfg(not(feature = "std"))]
static TAKEN: crate::sync::Lock<Vec<(AdvisoryKey, bool)>> = crate::sync::Lock::new(Vec::new());

/// A statement begins: nothing taken yet.
pub(crate) fn begin_statement() {
    #[cfg(feature = "std")]
    TAKEN.with(|t| t.borrow_mut().clear());
    #[cfg(not(feature = "std"))]
    TAKEN.lock().clear();
}

fn note_taken(key: AdvisoryKey, xact: bool) {
    #[cfg(feature = "std")]
    TAKEN.with(|t| t.borrow_mut().push((key, xact)));
    #[cfg(not(feature = "std"))]
    TAKEN.lock().push((key, xact));
}

fn drain_taken() -> Vec<(AdvisoryKey, bool)> {
    #[cfg(feature = "std")]
    return TAKEN.with(|t| core::mem::take(&mut *t.borrow_mut()));
    #[cfg(not(feature = "std"))]
    return core::mem::take(&mut *TAKEN.lock());
}

impl Engine {
    /// Take `key` for this session; `false` when another holds it.
    pub(crate) fn advisory_take(&self, key: AdvisoryKey, xact: bool) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let hold = held.entry(key).or_insert(Hold {
            owner: me,
            session: 0,
            xact: 0,
        });
        if hold.owner != me {
            return false;
        }
        if xact {
            hold.xact += 1;
        } else {
            hold.session += 1;
        }
        true
    }

    /// Release one session-level hold of `key`; `false`, with PG's warning,
    /// when this session holds none.
    pub(crate) fn advisory_release(&self, key: AdvisoryKey) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        let released = match held.get_mut(&key) {
            Some(h) if h.owner == me && h.session > 0 => {
                h.session -= 1;
                if h.session == 0 && h.xact == 0 {
                    held.remove(&key);
                }
                true
            }
            _ => false,
        };
        drop(held);
        if !released {
            self.eval_notices.lock().push((
                crate::NoticeSeverity::Warning,
                alloc::string::String::from("you don't own a lock of type ExclusiveLock"),
            ));
        }
        released
    }

    /// Drop this session's holds that `keep` rejects.
    fn advisory_drop(&self, keep: impl Fn(&AdvisoryKey, &mut Hold) -> bool) {
        let me = self.session_id();
        self.shared
            .advisory_locks
            .lock()
            .retain(|k, h| h.owner != me || keep(k, h));
    }

    /// `pg_advisory_unlock_all()`: every session-level hold of this session.
    pub(crate) fn advisory_release_all(&self) {
        self.advisory_drop(|k, h| {
            if k.0 == MYSQL {
                return true;
            }
            h.session = 0;
            h.xact > 0
        });
    }

    /// The transaction (or the statement outside one) ended: its
    /// transaction-level holds go.
    pub(crate) fn advisory_end_transaction(&self) {
        self.advisory_drop(|_, h| {
            h.xact = 0;
            h.session > 0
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
    }

    /// Whether the host runs a streamed SELECT's error again on the
    /// canonical path: the read path answers less, except a data exception,
    /// which the statement's own values raised.
    #[must_use]
    pub fn streamed_error_runs_again(e: &EngineError) -> bool {
        !crate::sqlstate::error_to_wire(e).0.starts_with("22")
    }

    /// A blocking request has to wait: what the statement took goes back.
    fn advisory_give_back_statement(&self) {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        for (key, xact) in drain_taken() {
            if let Some(h) = held.get_mut(&key).filter(|h| h.owner == me) {
                let n = if xact { &mut h.xact } else { &mut h.session };
                *n = n.saturating_sub(1);
                if h.session == 0 && h.xact == 0 {
                    held.remove(&key);
                }
            }
        }
    }

    /// Who holds `key`, any session.
    pub(crate) fn advisory_holder(&self, key: AdvisoryKey) -> Option<u32> {
        self.shared.advisory_locks.lock().get(&key).map(|h| h.owner)
    }

    /// MySQL's `RELEASE_ALL_LOCKS()`: how many holds of its named locks
    /// this session gave back.
    pub(crate) fn advisory_release_all_named(&self) -> i32 {
        let me = self.session_id();
        let mut n: i32 = 0;
        self.shared.advisory_locks.lock().retain(|k, h| {
            if h.owner == me && k.0 == MYSQL {
                n = n.saturating_add(i32::try_from(h.session).unwrap_or(i32::MAX));
                return false;
            }
            true
        });
        n
    }

    /// Every hold, for `pg_locks`: (key, holding session).
    pub(crate) fn advisory_holds(&self) -> Vec<(AdvisoryKey, u32)> {
        let held = self.shared.advisory_locks.lock();
        held.iter()
            .filter(|(k, _)| k.0 != MYSQL)
            .map(|(k, h)| (*k, h.owner))
            .collect()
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
        return Some(Ok(Value::Bool(engine.advisory_release(key))));
    }
    let got = engine.advisory_take(key, xact);
    if got {
        note_taken(key, xact);
    }
    Some(match (got, blocking) {
        (true, true) => Ok(Value::Void),
        (got, false) => Ok(Value::Bool(got)),
        (false, true) => {
            engine.advisory_give_back_statement();
            Err(EvalError::LockWouldBlock)
        }
    })
}
