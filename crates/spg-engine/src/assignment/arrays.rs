//! A settled value written into an array of a type made here: an array of
//! an enum or a composite takes no built-in array, an array of a domain
//! what an array of its base type takes.

use spg_sql::ast::Expr;
use spg_sql::namespace::display_key;
use spg_storage::{Catalog, ColumnSchema};

use super::{Src, refusal};
use crate::EngineError;

/// Refuse `e`, of type `from`, for column `col`, an array of the type with
/// key `key`. Only an ARRAY constructor's type is told apart: a column of
/// such an array is described as text[] as well.
pub(super) fn fit(
    (col, key): (&ColumnSchema, &str),
    e: &Expr,
    from: &Src,
    cat: &Catalog,
    what: &str,
) -> Result<(), EngineError> {
    let (Src::Builtin(from_ty), Expr::Array(_)) = (from, e) else {
        return Ok(());
    };
    let Some(element) = crate::describe::array_element_type(*from_ty) else {
        return Ok(());
    };
    let takes = match cat.domain_types().get(key) {
        Some(d) => crate::casts::assignable(element, d.base_type),
        None => !cat.enum_types().contains_key(key) && !cat.composite_types().contains_key(key),
    };
    if takes {
        return Ok(());
    }
    Err(refusal(
        col,
        &alloc::format!("{}[]", display_key(key)),
        from,
        what,
    ))
}
