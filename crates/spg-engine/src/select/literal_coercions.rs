//! The string literals a SELECT compares with, or computes against, a type
//! known without reading a row, and the string constants it casts.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::ColumnSchema;

/// 9.0.0 — every `(type, string literal)` pair a statement asks
/// PostgreSQL to coerce: an unknown literal meeting an operand whose
/// type is known without a row. See
/// [`crate::Engine::validate_literal_coercions`].
pub(super) fn collect_literal_coercions(
    e: &Expr,
    cols: &[ColumnSchema],
    out: &mut Vec<(spg_storage::DataType, alloc::string::String)>,
) {
    use spg_sql::ast::{BinOp, Literal};
    // The type an operand has without reading a row. A column or a cast
    // only: a call's result type is knowable too, but PostgreSQL then
    // resolves the OVERLOAD rather than the literal, which is a
    // different question.
    let certain = |x: &Expr| -> Option<spg_storage::DataType> {
        match x {
            Expr::Column(_) | Expr::Cast { .. } => crate::describe::describe_expr_type(x, cols),
            _ => None,
        }
    };
    // A string literal meeting a text-family type needs no coercion —
    // it IS one — and a json column takes any text the parser accepts,
    // which is the row-time path's question.
    let text_like = |t: spg_storage::DataType| {
        matches!(
            t,
            spg_storage::DataType::Text
                | spg_storage::DataType::Varchar(_)
                | spg_storage::DataType::Char(_)
                | spg_storage::DataType::Name
                | spg_storage::DataType::Json
                | spg_storage::DataType::Jsonb
        )
    };
    // The one walk, so a nested operand is reached the same way the top
    // one is. `for_each_node_mut` hands over every node including this.
    let mut walked = e.clone();
    let Ok(()) = walked.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            // a cast string is a constant, evaluated before any row is read
            if let Expr::Cast { expr, target } = node
                && let Expr::Literal(Literal::String(s)) = &**expr
                && let Some(ty) = crate::orderby::cast_target_type(target)
                && !text_like(ty)
            {
                out.push((ty, s.clone()));
            }
            if let Expr::Binary { lhs, op, rhs } = node
                && matches!(
                    op,
                    BinOp::Eq
                        | BinOp::NotEq
                        | BinOp::Lt
                        | BinOp::LtEq
                        | BinOp::Gt
                        | BinOp::GtEq
                        | BinOp::Add
                        | BinOp::Sub
                        | BinOp::Mul
                        | BinOp::Div
                )
            {
                for (a, b, left) in [(&**lhs, &**rhs, false), (&**rhs, &**lhs, true)] {
                    let (Some(ty), Expr::Literal(Literal::String(s))) = (certain(a), b) else {
                        continue;
                    };
                    let oid = crate::system_catalog::pg_type_oid(ty);
                    // the literal is read as the operator it reaches takes it:
                    // `tz + '1 hour'` an interval; a built-in type's operator it
                    // reaches none of is refused by the operand types, and a
                    // type of an extension's reads it as its own
                    let read =
                        crate::default_text::untyped_operand(&alloc::format!("{op}"), oid, left)
                            .and_then(crate::conversions::regtype_oid_to_name)
                            .and_then(crate::conversions::type_name_to_data_type)
                            .or_else(|| {
                                (crate::system_catalog::builtin_types::category(oid).is_none())
                                    .then(|| crate::eval::binop::vectors::any_dimension(ty))
                            });
                    if let Some(ty) = read.filter(|_| !text_like(ty)) {
                        out.push((ty, s.clone()));
                    }
                }
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}
