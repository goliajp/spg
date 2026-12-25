//! What a routine running writable changes in the session while it runs:
//! its own settings, and the SET and SET LOCAL its body makes.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::FunctionDef;

#[cfg(feature = "std")]
use super::locals::push;
use super::locals::{Change, Kind};
use super::{entries, on_path};
use crate::{Engine, EngineError};

/// What a routine running writable changed while it ran.
#[derive(Default)]
pub(super) struct Frame {
    pub(super) locals: Vec<Change>,
}

#[cfg(feature = "std")]
std::thread_local! {
    pub(super) static FRAMES: core::cell::RefCell<Vec<Frame>> = const { core::cell::RefCell::new(Vec::new()) };
}

/// Whether a routine is running writable on this thread.
pub(crate) fn in_frame() -> bool {
    #[cfg(feature = "std")]
    return FRAMES.with(|f| !f.borrow().is_empty());
    #[cfg(not(feature = "std"))]
    false
}

/// A plain SET of `name`, which held `before`: kept when the routine
/// making it returns, and over any SET LOCAL of it made before, unless an
/// EXCEPTION block it ran in rolls back. `undo` outside a transaction block.
pub(crate) fn note_plain(name: &str, before: Option<String>, undo: bool) {
    #[cfg(feature = "std")]
    push(Change {
        name: name.to_ascii_lowercase(),
        before,
        kind: Kind::Plain { undo },
    });
    #[cfg(not(feature = "std"))]
    let _ = (name, before, undo);
}

/// A SET LOCAL of `name` outside a transaction block, which held `before`:
/// the routine running takes it back when it returns, or else the
/// statement when it ends, as its implicit transaction does in PostgreSQL.
/// False where nothing can take it back.
pub(crate) fn scoped_local(name: &str, before: Option<String>) -> bool {
    #[cfg(feature = "std")]
    {
        push(Change {
            name: name.to_ascii_lowercase(),
            before,
            kind: Kind::Local,
        });
        true
    }
    #[cfg(not(feature = "std"))]
    {
        let _ = (name, before);
        false
    }
}

impl Engine {
    /// Run `f`, a writable call of `def`, with `def`'s settings in this
    /// session. Afterwards each setting, and each SET LOCAL the body made
    /// outside a transaction block, is put back, unless the body changed
    /// it with a plain SET, which stays.
    pub(crate) fn in_routine<R>(
        &mut self,
        def: &FunctionDef,
        f: impl FnOnce(&mut Self) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let set = entries(def);
        for (name, _) in &set {
            self.check_parameter_change(name, crate::parameter_acls::Via::Set)?;
        }
        if !set.is_empty() {
            // before `def`'s values are written: what the transaction keeps
            // and goes back to is the session's
            let _ = self.tx_gucs();
        }
        let params = &mut self.sess_settings_mut().session_params;
        let before: Vec<Change> = (set.iter())
            .map(|(n, v)| Change {
                name: n.clone(),
                before: params.insert(n.clone(), v.clone()),
                kind: Kind::Local,
            })
            .collect();
        self.refresh_render_style();
        #[cfg(feature = "std")]
        FRAMES.with(|f| f.borrow_mut().push(Frame::default()));
        let role = String::from(self.current_role());
        let out = on_path(&def.config, &role, || f(self));
        #[cfg(feature = "std")]
        let frame = FRAMES.with(|f| f.borrow_mut().pop()).unwrap_or_default();
        #[cfg(not(feature = "std"))]
        let frame = Frame::default();
        // a routine shares its caller's transaction: a change to a setting
        // its SET clause does not name goes to the caller, or lasts the
        // statement; a SET LOCAL of one its SET clause names ends with it,
        // and a plain SET of one goes up holding the value before the call
        let mut own = before;
        let mut up = Vec::new();
        for c in frame.locals {
            let Some(at) = own.iter().position(|o| o.name == c.name) else {
                up.push(c);
                continue;
            };
            if let Kind::Plain { undo } = c.kind {
                up.push(Change {
                    name: c.name.clone(),
                    before: own[at].before.clone(),
                    kind: Kind::Plain { undo },
                });
            }
            own.push(c);
        }
        #[cfg(feature = "std")]
        up.into_iter().for_each(push);
        #[cfg(not(feature = "std"))]
        drop(up);
        self.settle(own);
        self.refresh_render_style();
        out
    }

    /// Set `name` back to `old`, or to no value of the session's own, as a
    /// SET does: what the session reads by the setting follows it (the
    /// search path's names, a string's escapes).
    pub(super) fn put_back(&mut self, name: String, old: Option<String>) {
        match old {
            Some(v) => self.set_session_param(name, spg_sql::ast::SetValue::String(v)),
            None => self.clear_session_param(&name),
        }
    }
}
