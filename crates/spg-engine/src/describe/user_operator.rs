//! Result types for user operators and explicitly qualified operators.

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, describe_expr_in, distances, routine_shape};
use crate::user_operators::{binary_builtin_type, extension_spelling, prefix_function};

pub(super) fn shape(
    name: &str,
    left: Option<&Expr>,
    right: &Expr,
    columns: &[ColumnSchema],
    catalog: Option<&Catalog>,
) -> Option<ExprShape> {
    if let Some(expr) = extension_spelling::catalog_builtin(name, left, right) {
        return describe_expr_in(&expr, columns, catalog);
    }
    let Some(lhs) = left else {
        let function = prefix_function(catalog?, name, right, columns)?;
        return routine_shape::declared_shape("?column?", &function.returns);
    };
    if matches!(
        spg_sql::namespace::bare_of(name),
        "<+>" | "<~>" | "<%>" | "<->" | "<#>" | "<=>"
    ) {
        let ours = distances::over(describe_expr_in(lhs, columns, catalog)?.ty);
        return ours.then(|| ExprShape {
            name: String::from("?column?"),
            ty: DataType::Float,
            nullable: true,
        });
    }
    Some(ExprShape {
        name: String::from("?column?"),
        ty: binary_builtin_type(catalog?, name, lhs, right, columns)?,
        nullable: true,
    })
}
