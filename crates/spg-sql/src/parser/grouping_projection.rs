//! The GROUPING mask and its column name in a lowered grouping-set branch.

use alloc::boxed::Box;
use alloc::string::String;

use super::Parser;
use crate::ast::{CastTarget, Expr, Literal};

impl Parser {
    pub(super) fn substitute_grouping_item(
        expr: &mut Expr,
        alias: &mut Option<String>,
        dropped: &[Expr],
    ) {
        if alias.is_none() {
            let mut inner = &*expr;
            while let Expr::Cast { expr, .. } = inner {
                inner = expr;
            }
            if grouping_args(inner).is_some() {
                *alias = Some(String::from("grouping"));
            }
        }
        Self::substitute_grouping_calls(expr, dropped);
    }
}

pub(super) fn folded_mask(expr: &Expr, dropped: &[Expr]) -> Option<Expr> {
    let mask = grouping_args(expr)?.iter().fold(0, |mask, arg| {
        (mask << 1) | i64::from(dropped.contains(arg))
    });
    // keep ORDER BY from reading the substituted mask as a column position
    Some(Expr::Cast {
        expr: Box::new(Expr::Literal(Literal::Integer(mask))),
        target: CastTarget::Int,
    })
}

fn grouping_args(expr: &Expr) -> Option<&[Expr]> {
    match expr {
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("grouping") => {
            Some(args)
        }
        _ => None,
    }
}
