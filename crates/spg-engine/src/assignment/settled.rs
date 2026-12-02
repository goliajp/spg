//! The type an expression has before any row is read, where it is
//! settled without looking at the values.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp as B, CastTarget, Expr, Literal, UnOp};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{Scope, Src, resolved, untyped};

/// The type of `e` when it is settled before any row is read.
pub(super) fn settled(e: &Expr, scope: &Scope<'_>, cat: &Catalog) -> Option<Src> {
    let builtin = |t: Option<DataType>| t.map(Src::Builtin);
    match e {
        Expr::Literal(
            Literal::Integer(_)
            | Literal::Float(_)
            | Literal::Numeric { .. }
            | Literal::NumericBig(_)
            | Literal::Bool(_)
            | Literal::Timestamp { .. }
            | Literal::TimestampTz { .. }
            | Literal::Date { .. },
        ) => builtin(crate::describe::describe_expr_type(e, &[])),
        Expr::Column(c) => {
            let col = scope.column(c.qualifier.as_deref(), &c.name)?;
            match crate::user_type_arrays::column_user_type(cat, col) {
                None => Some(Src::Builtin(col.ty)),
                Some((k, false)) => Some(Src::made(cat, k)),
                Some(_) => None,
            }
        }
        Expr::Array(items) => {
            let types = items
                .iter()
                .filter(|x| !untyped(x))
                .map(|x| match settled(x, scope, cat) {
                    Some(Src::Builtin(t)) => Some(t),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            builtin(crate::user_type_arrays::array_of(resolved(&types)?))
        }
        Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("row") => Some(Src::Record),
        Expr::FunctionCall { name, .. } => match cat.user_type_key(name) {
            Some(k) if crate::range_user::constructs(cat, name) => Some(Src::made(cat, &k)),
            _ => builtin(described(e, scope, cat)),
        },
        Expr::Cast { target, .. } => {
            if let CastTarget::Named(n) = target
                && let Some((k, array)) = crate::user_type_arrays::resolve_type_name(cat, n)
            {
                return (!array).then(|| Src::made(cat, &k));
            }
            builtin(crate::describe::describe_expr_type(e, &[]))
        }
        // an operator whose result type does not depend on its operands
        Expr::Binary { op, .. } => match op {
            B::Eq
            | B::NotEq
            | B::Lt
            | B::LtEq
            | B::Gt
            | B::GtEq
            | B::And
            | B::Or
            | B::IsDistinctFrom
            | B::IsNotDistinctFrom => builtin(Some(DataType::Bool)),
            B::JsonGetText | B::JsonGetPathText => builtin(Some(DataType::Text)),
            // a concatenation with a string on one side is text, with an
            // array an array
            B::Concat => builtin(described(e, scope, cat).filter(|t| {
                *t == DataType::Text || crate::describe::array_element_type(*t).is_some()
            })),
            _ => None,
        },
        Expr::Unary { op: UnOp::Not, .. }
        | Expr::IsNull { .. }
        | Expr::BoolTest { .. }
        | Expr::Like { .. }
        | Expr::Exists { .. }
        | Expr::InList { .. }
        | Expr::InSubquery { .. }
        | Expr::RowInSubquery { .. }
        | Expr::RowCmpSubquery { .. }
        | Expr::AnyAll { .. } => builtin(Some(DataType::Bool)),
        _ => None,
    }
}

/// The type `describe` gives `e`: against the one table in scope, else
/// with each column `e` reads taken first as an integer and then as text,
/// a type only when both agree, since then it does not depend on columns
/// this scope does not know (a function or a join in FROM).
fn described(e: &Expr, scope: &Scope<'_>, cat: &Catalog) -> Option<DataType> {
    let describe = |cols: &[ColumnSchema]| crate::describe::describe_expr_in(e, cols, Some(cat));
    if let [(_, cols)] = scope.tables.as_slice() {
        return describe(cols).map(|s| s.ty);
    }
    let mut names: Vec<String> = Vec::new();
    let mut subquery = false;
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n {
                names.push(c.name.clone());
            }
            Ok(())
        },
        &mut |_| {
            subquery = true;
            Ok(())
        },
    );
    if subquery {
        return None;
    }
    let as_type = |ty| -> Vec<ColumnSchema> {
        names
            .iter()
            .map(|n| ColumnSchema::new(n.as_str(), ty, true))
            .collect()
    };
    let int = describe(&as_type(DataType::Int))?.ty;
    (describe(&as_type(DataType::Text))?.ty == int).then_some(int)
}
