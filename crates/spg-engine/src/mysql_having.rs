//! MySQL's HAVING without GROUP BY over a query with no aggregate: MySQL
//! 9.7.2 filters the rows by it, the select list's aliases in scope (`select
//! userId + 1 as Next from u having next > 2`). SPG took any HAVING for an
//! aggregate query and refused it (1140). Such a HAVING joins the WHERE, each
//! alias it names replaced by the item it names.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, SelectItem, SelectStatement, Statement};

use crate::EngineError;

pub(crate) fn lower_having(stmt: &mut Statement) -> Result<(), EngineError> {
    match stmt {
        Statement::Select(s) => lower(s),
        _ => Ok(()),
    }
}

fn lower(s: &mut SelectStatement) -> Result<(), EngineError> {
    if s.having.is_none()
        || s.group_by.is_some()
        || s.group_by_all
        || !s.unions.is_empty()
        || crate::aggregate::uses_aggregate_ignoring_group_by(s)
    {
        return Ok(());
    }
    let aliases: Vec<(String, Expr)> = (s.items.iter())
        .filter_map(|item| match item {
            SelectItem::Expr {
                expr,
                alias: Some(a),
            } => Some((a.clone(), expr.clone())),
            _ => None,
        })
        .collect();
    let Some(mut having) = s.having.clone() else {
        return Ok(());
    };
    let mut windowed: Option<String> = None;
    crate::expr_analysis::rewrite_nodes_mut(&mut having, &mut |e| {
        let Expr::Column(c) = e else {
            return false;
        };
        let item = (aliases.iter())
            .find(|(a, _)| c.qualifier.is_none() && a.eq_ignore_ascii_case(&c.name));
        if let Some((a, x)) = item {
            if crate::window::expr_has_window_pub(x) {
                windowed.get_or_insert_with(|| a.clone());
            }
            *e = x.clone();
        }
        true
    });
    // a window's value exists only after the rows are filtered (3594, the
    // stray quote MySQL's own)
    if let Some(a) = windowed {
        return Err(EngineError::Unsupported(alloc::format!(
            "You cannot use the alias '{a}' of an expression containing a window function in \
             this context.'"
        )));
    }
    s.having = None;
    s.where_ = Some(match s.where_.take() {
        Some(w) => Expr::Binary {
            lhs: Box::new(w),
            op: BinOp::And,
            rhs: Box::new(having),
        },
        None => having,
    });
    Ok(())
}
