//! A call by a name a built-in has too that reaches a user function: bound
//! to that function where an expression is stored, and written bare again
//! where the reader's path would choose the same one.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

/// Each call in a SQL-standard routine body that reaches a user function by
/// a name a built-in has too, bound to that function and its arguments
/// converted as a view's are, `outer` the parameters it reads.
pub(crate) fn bind_shadowing(s: &mut SelectStatement, outer: &[ColumnSchema], cat: &Catalog) {
    super::each_call(s, outer, cat, &mut |name, args, cols| {
        if super::super::builtin_procs::is_name(name) {
            super::convert_args(name, args, cols, cat, true);
        }
    });
}

/// A call `name(args)` by a name a built-in has too, bound to the user
/// function its arguments' types reach on the path.
pub(crate) fn bind_shadowing_call(
    name: &mut String,
    args: &[Expr],
    cols: &[ColumnSchema],
    cat: &Catalog,
) {
    if !spg_sql::namespace::is_qualified(name)
        && super::super::builtin_procs::is_name(name)
        && let Some(def) = super::reached_over(cat, name, args, cols)
    {
        *name = def.written_name();
    }
}

/// Each call bound to a user function by a name a built-in has too, written
/// bare where the path's own choice for its arguments is that function.
pub(crate) fn write_calls(s: &mut SelectStatement, cat: &Catalog) {
    super::each_call(s, &[], cat, &mut |name, args, cols| {
        write_call(name, args, cols, cat)
    });
}

/// A call bound to a user function by a name a built-in has too, written
/// bare where the path's own choice for its arguments, typed by `cols`, is
/// that function.
pub(crate) fn write_call(name: &mut String, args: &[Expr], cols: &[ColumnSchema], cat: &Catalog) {
    use spg_sql::namespace::{bare_of, is_qualified};
    if is_qualified(name)
        && super::super::builtin_procs::is_name(bare_of(name))
        && let Some(bound) = super::reached_over(cat, name, args, cols)
        && let Some(found) = super::reached_over(cat, bare_of(name), args, cols)
        && core::ptr::eq(bound, found)
    {
        *name = String::from(bare_of(name));
    }
}
