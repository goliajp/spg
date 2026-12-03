//! A bare function or type name as SQL must write it when `public` is off
//! the search path: `public.f`, where the path does not reach `public` on
//! its own. A name the path finds in another schema needs nothing, and nor
//! does a call a built-in of the same signature answers. Asked only of the
//! path, a path that leaves `public` out found no `f` at all, and a dumped
//! default `f(1)` could not be restored.

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_sql::namespace::{PUBLIC, schema_of, written_key};
use spg_storage::{Catalog, ColumnSchema};

/// [`function`] for a call: where a built-in has the name too, only when the
/// arguments' types reach the user's. A view's calls are bound to theirs when
/// it is made, so a bare one there is the built-in's.
pub(super) fn called(
    cat: &Catalog,
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<String> {
    let written = function(cat, name)?;
    let shared = crate::default_text::builtin_procs::is_name(name);
    let users = || crate::default_text::user_call_args::reached_over(cat, &written, args, cols);
    (!shared || users().is_some()).then_some(written)
}

fn function(cat: &Catalog, name: &str) -> Option<String> {
    let found = cat.functions_on_path(name).first().copied();
    let f = found.or_else(|| {
        cat.functions_named(&cat.in_this_database(name))
            .first()
            .copied()
    })?;
    // a built-in of the same signature comes first, and the call is its
    let types = spg_storage::signature::identity_types(&f.args_repr);
    let builtin = crate::system_catalog::is_builtin_function(f.bare_name(), Some(&types));
    (f.schema() == PUBLIC && !builtin).then(|| f.written_name())
}

pub(super) fn user_type(cat: &Catalog, name: &str) -> Option<String> {
    let key = cat.user_type_key(name).or_else(|| {
        let key = cat.in_this_database(name).into_owned();
        let held = cat.enum_types().contains_key(&key)
            || cat.composite_types().contains_key(&key)
            || cat.domain_types().contains_key(&key);
        held.then_some(key)
    })?;
    (schema_of(&key) == PUBLIC).then(|| written_key(&key))
}
