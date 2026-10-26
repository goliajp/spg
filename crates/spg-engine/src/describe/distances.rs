//! pgvector's distance operators answer double precision over a vector,
//! a halfvec or a bit string.

use alloc::string::ToString;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, describe_expr_in};

pub(super) fn over(lhs: &Expr, cols: &[ColumnSchema], cat: Option<&Catalog>) -> Option<ExprShape> {
    let ty = describe_expr_in(lhs, cols, cat)?.ty;
    let ours = matches!(
        ty,
        DataType::Vector { .. } | DataType::Bit(_) | DataType::BitVarying(_)
    );
    ours.then(|| ExprShape {
        name: "?column?".to_string(),
        ty: DataType::Float,
        nullable: true,
    })
}
