use spg_sql::ast::{BinOp, Expr, Literal, SelectItem, SelectStatement};
use spg_sql::element_position::Element;
use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::conversions::{pg_type_name_for_error, types_unify};
use crate::{EngineError, eval::EvalError};

/// An OID compares with an integer or another OID-like type, but not with a
/// typed numeric value. A bare string remains unknown until operator resolution.
pub(super) fn validate(stmt: &SelectStatement, cat: &Catalog) -> Result<(), EngineError> {
    let cols = crate::describe::columns::named(cat, stmt);
    let items = stmt.items.iter().filter_map(|item| match item {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    match items
        .chain(&stmt.where_)
        .chain(&stmt.having)
        .find_map(|e| refusal(e, &cols))
    {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn certain(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    match e {
        Expr::Literal(Literal::String(_)) => None,
        Expr::Column(_) | Expr::Cast { .. } | Expr::Literal(_) => {
            crate::describe::describe_expr_type(e, cols)
        }
        _ => None,
    }
}

fn oidish(t: DataType) -> bool {
    matches!(
        t,
        DataType::Oid
            | DataType::RegClass
            | DataType::RegType
            | DataType::RegProc
            | DataType::Reg(_)
    )
}

fn comparison_error(
    a: DataType,
    b: DataType,
    op: &'static str,
    lhs: &Expr,
    rhs: &Expr,
) -> EngineError {
    let err = EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator does not exist: {} {op} {}\nHINT:  No operator matches the given name and \
             argument types. You might need to add explicit type casts.",
            pg_type_name_for_error(a),
            pg_type_name_for_error(b)
        ),
    });
    let at = match (lhs, rhs) {
        (Expr::Column(c), _) if let Some(from) = c.token.index() => {
            Element::ComparisonAfterName { from, op }
        }
        (_, Expr::Column(c)) if let Some(before) = c.token.index() => Element::OperatorBefore {
            before,
            op: op.into(),
        },
        _ => return err,
    };
    EngineError::Located {
        at,
        inner: alloc::boxed::Box::new(err),
    }
}

fn refusal(e: &Expr, cols: &[ColumnSchema]) -> Option<EngineError> {
    match e {
        Expr::Binary { op, lhs, rhs } => {
            let spelling = match op {
                BinOp::Eq => "=",
                BinOp::NotEq => "<>",
                BinOp::Lt => "<",
                BinOp::LtEq => "<=",
                BinOp::Gt => ">",
                BinOp::GtEq => ">=",
                _ => {
                    return refusal(lhs, cols).or_else(|| refusal(rhs, cols));
                }
            };
            if let (Some(a), Some(b)) = (certain(lhs, cols), certain(rhs, cols))
                && (oidish(a) || oidish(b))
                && !types_unify(a, b)
            {
                return Some(comparison_error(a, b, spelling, lhs, rhs));
            }
            refusal(lhs, cols).or_else(|| refusal(rhs, cols))
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            refusal(expr, cols)
        }
        Expr::FunctionCall { args, .. } => args.iter().find_map(|a| refusal(a, cols)),
        _ => None,
    }
}
