//! `'…'::regproc` of a user function or aggregate: the name read as
//! `regprocin` reads it, quoted parts kept as written and the rest folded,
//! a written `public.` looked up there and not along the search path.

use alloc::vec::Vec;

use spg_storage::{Catalog, Value};

use super::EvalError;

/// The regproc `text` names, or `None` when no user function or aggregate
/// has that name, for the built-ins to answer.
pub(crate) fn user_function(
    cat: &Catalog,
    text: &str,
) -> Option<Result<Value<'static>, EvalError>> {
    let written = match super::relation_name::written_key(text) {
        Ok(w) => w,
        Err(e) => return Some(Err(e)),
    };
    let bare = spg_sql::namespace::bare_of(&written);
    // the path's lookup folds case, and a quoted name does not
    let named: Vec<_> = cat
        .functions_on_path(&written)
        .into_iter()
        .filter(|f| f.bare_name() == bare)
        .collect();
    match named.as_slice() {
        [] => crate::system_catalog::aggregate_regproc(cat, &written, None).map(Ok),
        [f] => {
            let oid = crate::system_catalog::function_oid(cat, &f.name)?;
            crate::reg_names::user_regproc(cat, &Value::BigInt(oid)).map(Ok)
        }
        _ => Some(Err(EvalError::TypeMismatch {
            detail: alloc::format!("more than one function named \"{}\"", text.trim()),
        })),
    }
}
