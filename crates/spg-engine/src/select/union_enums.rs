use alloc::borrow::Cow;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, Value};

use crate::EngineError;

/// Check an untyped scalar enum input even when this branch reads no rows.
pub(super) fn check(
    arm: &SelectStatement,
    at: usize,
    target: &ColumnSchema,
    cat: &Catalog,
) -> Result<(), EngineError> {
    let Some(key) = target.user_enum_type.as_deref() else {
        return Ok(());
    };
    if crate::describe::array_element_type(target.ty).is_some() {
        return Ok(());
    }
    let Some(SelectItem::Expr {
        expr: Expr::Literal(Literal::String(text)),
        ..
    }) = arm.items.get(at)
    else {
        return Ok(());
    };
    let Some(def) = cat.enum_types().get(key) else {
        return Ok(());
    };
    let name = crate::user_casts::shown(cat, key);
    crate::eval::apply_enum_cast(Value::Text(Cow::Borrowed(text)), def, &name)?;
    Ok(())
}
