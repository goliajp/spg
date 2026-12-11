//! What a routine running writable changes in the session while it runs:
//! its own settings, and the SET and SET LOCAL its body makes.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::FunctionDef;

use super::{entries, on_path};
use crate::{Engine, EngineError};

/// What a routine running writable changed while it ran: the parameters
/// a plain SET set, and those a SET LOCAL outside a transaction block set,
/// with the value each had before.
#[derive(Default)]
struct Frame {
    plain: alloc::collections::BTreeSet<String>,
    locals: Vec<(String, Option<String>)>,
}

#[cfg(feature = "std")]
std::thread_local! {
    static FRAMES: core::cell::RefCell<Vec<Frame>> = const { core::cell::RefCell::new(Vec::new()) };
    /// SET LOCALs routines with no SET clause of their own made outside a
    /// transaction block: they last until the statement ends, as its
    /// implicit transaction does in PostgreSQL.
    static STATEMENT_LOCALS: core::cell::RefCell<Vec<(String, Option<String>)>> =
        const { core::cell::RefCell::new(Vec::new()) };
}

/// Whether a routine is running writable on this thread.
pub(crate) fn in_frame() -> bool {
    #[cfg(feature = "std")]
    return FRAMES.with(|f| !f.borrow().is_empty());
    #[cfg(not(feature = "std"))]
    false
}

/// A plain SET of `name`: kept when the routine making it returns.
pub(crate) fn note_plain(name: &str) {
    #[cfg(feature = "std")]
    FRAMES.with(|f| {
        if let Some(top) = f.borrow_mut().last_mut() {
            top.plain.insert(name.to_ascii_lowercase());
        }
    });
    #[cfg(not(feature = "std"))]
    let _ = name;
}

/// A SET LOCAL of `name` outside a transaction block, which held `before`:
/// whether a routine is running to take it back when it returns.
pub(crate) fn scoped_local(name: &str, before: Option<String>) -> bool {
    #[cfg(feature = "std")]
    return FRAMES.with(|f| match f.borrow_mut().last_mut() {
        Some(top) => {
            top.locals.push((name.to_ascii_lowercase(), before));
            true
        }
        None => false,
    });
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
        let params = &mut self.sess_settings_mut().session_params;
        let mut before: Vec<(String, Option<String>)> = (set.iter())
            .map(|(n, v)| (n.clone(), params.insert(n.clone(), v.clone())))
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
        // with no settings of its own a routine shares its caller's
        // transaction: its SET LOCALs go to the caller, or last the statement
        #[cfg(feature = "std")]
        let frame = if def.config.is_empty() {
            let locals = frame.locals;
            FRAMES.with(|f| match f.borrow_mut().last_mut() {
                Some(up) => up.locals.extend(locals),
                None => STATEMENT_LOCALS.with(|s| s.borrow_mut().extend(locals)),
            });
            Frame {
                plain: frame.plain,
                locals: Vec::new(),
            }
        } else {
            frame
        };
        before.extend(frame.locals);
        for (name, old) in before.into_iter().rev() {
            if !frame.plain.contains(&name) {
                self.put_back(name, old);
            }
        }
        self.refresh_render_style();
        out
    }

    /// Set `name` back to `old`, or to no value of the session's own, as a
    /// SET does: what the session reads by the setting follows it (the
    /// search path's names, a string's escapes).
    fn put_back(&mut self, name: String, old: Option<String>) {
        match old {
            Some(v) => self.set_session_param(name, spg_sql::ast::SetValue::String(v)),
            None => self.clear_session_param(&name),
        }
    }
}

impl Engine {
    /// Put back the settings the statement's routines changed with SET
    /// LOCAL outside a transaction block, now that the statement is over.
    pub(crate) fn end_statement_locals(&mut self) {
        #[cfg(feature = "std")]
        {
            let locals = STATEMENT_LOCALS.with(|s| core::mem::take(&mut *s.borrow_mut()));
            if locals.is_empty() {
                return;
            }
            for (name, old) in locals.into_iter().rev() {
                self.put_back(name, old);
            }
            self.refresh_render_style();
        }
    }
}
