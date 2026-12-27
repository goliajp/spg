//! The sequences a routine's body calls on, held as a statement's own
//! are: `r := nextval('s')` in a PL/pgSQL body is evaluated with no
//! catalog at hand, so the copy it draws from is taken before the body
//! runs, where the engine is, and written back where the statement ends.
//! Also the name a sequence call gives its column.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::lexer::Token;

use spg_storage::SequenceDef;

use super::{Op, Slot, with};

/// A statement that can write the sequences back is running.
pub(crate) fn open() -> bool {
    with(|d| d.open)
}

/// The key a sequence written `name` is held under, when it is held.
pub(crate) fn held_key(name: &str) -> Option<String> {
    with(|d| {
        let key = d
            .written
            .get(name)
            .cloned()
            .unwrap_or_else(|| String::from(name));
        d.slots.get(&key).is_some_and(|s| !s.gone).then_some(key)
    })
}

/// Hold `def` for this statement, unless it already is.
pub(super) fn seed(key: &str, oid: Option<u32>, def: SequenceDef, session_currval: Option<i64>) {
    with(|d| {
        d.slots.entry(String::from(key)).or_insert(Slot {
            def,
            oid,
            drawn: None,
            session_currval,
            order: 0,
            touched: false,
            gone: false,
        });
    });
}

/// Copy again the sequences `other` says the name is another's of now; one
/// that is gone is let go.
pub(crate) fn copy_again(other: impl Fn(&str) -> bool, cat: &spg_storage::Catalog) {
    with(|d| {
        d.slots.retain(|key, slot| {
            if !other(key) {
                return true;
            }
            (slot.drawn, slot.touched, slot.gone) = (None, false, false);
            slot.oid = crate::sequence::identity::oid_of(cat, key);
            let now = cat.sequence(key).map(|def| slot.def = def.clone());
            now.is_some()
        });
    });
}

/// Sequence `old` is now `new` of this OID, which stands at `now`; what was drawn is
/// written out. The old key holds nothing to write back over the sequence
/// and draws nothing; one the sequence held before under `new` holds it again.
pub(crate) fn renamed(old: &str, new: &str, oid: Option<u32>, now: &SequenceDef) {
    with(|d| {
        if let Some(slot) = d.slots.get_mut(old) {
            (slot.touched, slot.gone) = (false, true);
        }
        if let Some(slot) = d.slots.get_mut(new) {
            (slot.def, slot.oid) = (now.clone(), oid);
            (slot.drawn, slot.touched, slot.gone) = (None, false, false);
        }
    });
}

/// Why `call` (`nextval`, `currval`, `setval`) on `name` was left unheld
/// for the running statement: the error PostgreSQL answers it with.
pub(crate) fn refusal(call: &str, name: &str) -> Option<crate::eval::EvalError> {
    let at = alloc::format!("{call}:{name}");
    let (code, message) = with(|d| {
        let renamed = (d.written.get(name))
            .and_then(|key| d.slots.get(key))
            .is_some_and(|s| s.gone);
        let gone = || (String::from("42P01"), relation_missing(name));
        d.refused.get(&at).cloned().or_else(|| renamed.then(gone))
    })?;
    let sqlstate = alloc::borrow::Cow::Owned(code);
    Some(crate::eval::EvalError::Raised { sqlstate, message })
}

fn relation_missing(name: &str) -> String {
    alloc::format!("relation \"{name}\" does not exist")
}

/// Whether `text` calls a sequence function on a sequence it names.
pub(crate) fn names_sequences(text: &str) -> bool {
    !calls_in(text).is_empty()
}

/// Each `nextval('s')`, `currval('s')` and `setval('s', …)` in `text`.
pub(crate) fn calls_in(text: &str) -> Vec<(Op, String)> {
    let Ok(tokens) = spg_sql::lexer::tokenize_stored(text) else {
        return Vec::new();
    };
    tokens
        .windows(3)
        .filter_map(|w| match w {
            [Token::Ident(f), Token::LParen, Token::String(s)] => {
                let op = match f.to_ascii_lowercase().as_str() {
                    "nextval" => Op::Next,
                    "currval" => Op::Curr,
                    "setval" => Op::Set,
                    _ => return None,
                };
                Some((op, s.clone()))
            }
            _ => None,
        })
        .collect()
}

impl crate::Engine {
    /// What the running statement holds of sequence `old` goes to `new`.
    pub(crate) fn draws_renamed(&self, old: &str, new: &str) {
        let now = match self.shared_sequence_key(new) {
            Some(at) => self.world.catalog.sequence(&at),
            None => self.active_catalog().sequence(new),
        };
        if let Some(now) = now {
            renamed(old, new, self.sequence_oid(new), now);
        }
    }

    /// Hold what `text` calls on for the running statement. A name that
    /// is no sequence, or not one the caller may use so, is left unheld:
    /// the call fails where the body reaches it, with [`refusal`].
    pub(crate) fn hold_named_sequences(&self, text: &str) {
        use spg_storage::priv_bits as pb;
        for (op, name) in calls_in(text) {
            let key = crate::sequence::names::sequence_written_in(self.active_catalog(), &name);
            let wanted = match op {
                Op::Next => pb::USAGE | pb::UPDATE,
                Op::Set => pb::UPDATE,
                _ => pb::USAGE | pb::SELECT,
            };
            let def = (self.shared_sequence_key(&key))
                .and_then(|at| self.world.catalog.sequence(&at))
                .or_else(|| self.active_catalog().sequence(&key))
                .cloned();
            let read_only = matches!(op, Op::Next | Op::Set) && self.transaction_read_only();
            let call = match op {
                Op::Next => "nextval",
                Op::Set => "setval",
                _ => "currval",
            };
            // the call then fails as PostgreSQL refuses it
            let refuse = |code: &str, message: String| {
                let at = alloc::format!("{call}:{name}");
                with(|d| d.refused.insert(at, (code.into(), message)));
            };
            let Some(def) = def else {
                refuse("42P01", relation_missing(&name));
                continue;
            };
            if read_only {
                let msg = alloc::format!("cannot execute {call}() in a read-only transaction");
                refuse("25006", msg);
                continue;
            }
            if let Err(e) = self.acl_require_sequence(&key, wanted) {
                let (code, message) = crate::sqlstate::error_to_wire(&e);
                refuse(&code, message);
                continue;
            }
            with(|d| d.written.insert(name.clone(), key.clone()));
            seed(
                &key,
                self.sequence_oid(&key),
                def,
                self.session_currval(&key),
            );
        }
    }
}

/// `SELECT nextval('s')` names its column `nextval`, as PostgreSQL does
/// (and `setval`, `currval`, `lastval` likewise);
/// the rewritten call would otherwise name it after the draw.
pub(super) fn name_draw_columns(s: &mut spg_sql::ast::SelectStatement) {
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
