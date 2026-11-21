//! A read-only walk over an expression's nodes.

use alloc::vec::Vec;

use crate::ast::{Expr, SelectStatement};

impl Expr {
    /// Hand every expression node, this one included, to `on_node`, and every
    /// `SelectStatement` nested directly in it to `f`, without descending into
    /// those; the read-only twin of [`Expr::for_each_node_mut`]. The match has
    /// no wildcard, so a new `Expr` variant must say which nodes it holds.
    ///
    /// # Errors
    /// Whatever either callback returns.
    pub fn for_each_node<'a, E>(
        &'a self,
        on_node: &mut impl FnMut(&'a Self) -> Result<(), E>,
        f: &mut impl FnMut(&'a SelectStatement) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut stack: Vec<&'a Self> = alloc::vec![self];
        while let Some(e) = stack.pop() {
            on_node(e)?;
            match e {
                Self::Literal(_) | Self::Column(_) | Self::Placeholder(_) => {}
                Self::NamedArg { expr, .. }
                | Self::Collate { expr, .. }
                | Self::Variadic(expr)
                | Self::Unary { expr, .. }
                | Self::Cast { expr, .. }
                | Self::FieldAccess { base: expr, .. }
                | Self::IsNull { expr, .. }
                | Self::BoolTest { expr, .. }
                | Self::Extract { source: expr, .. } => stack.push(expr),
                Self::Binary { lhs, rhs, .. } => {
                    stack.push(lhs);
                    stack.push(rhs);
                }
                Self::Like { expr, pattern, .. } => {
                    stack.push(expr);
                    stack.push(pattern);
                }
                Self::UserOperator { left, right, .. } => {
                    if let Some(l) = left {
                        stack.push(l);
                    }
                    stack.push(right);
                }
                Self::ArraySubscript { target, index } => {
                    stack.push(target);
                    stack.push(index);
                }
                Self::ArraySlice { target, lo, hi } => {
                    stack.push(target);
                    stack.extend(lo.iter().chain(hi.iter()).map(|b| &**b));
                }
                Self::AnyAll { expr, array, .. } => {
                    stack.push(expr);
                    stack.push(array);
                }
                Self::FunctionCall { args, .. } | Self::Array(args) => {
                    stack.extend(args.iter());
                }
                Self::AggregateOrdered {
                    call,
                    order_by,
                    filter,
                    ..
                } => {
                    stack.push(call);
                    stack.extend(order_by.iter().map(|o| &o.expr));
                    stack.extend(filter.iter().map(|b| &**b));
                }
                Self::WindowFunction {
                    args,
                    partition_by,
                    order_by,
                    filter,
                    ..
                } => {
                    // `frame` bounds hold folded numbers / interval
                    // parts, never expressions — nothing to visit there.
                    stack.extend(args.iter().chain(partition_by.iter()));
                    stack.extend(order_by.iter().map(|(e, _, _)| e));
                    stack.extend(filter.iter().map(|b| &**b));
                }
                Self::InList { expr, list, .. } => {
                    stack.push(expr);
                    stack.extend(list.iter());
                }
                Self::Case {
                    operand,
                    branches,
                    else_branch,
                } => {
                    stack.extend(operand.iter().chain(else_branch.iter()).map(|b| &**b));
                    for (when, then) in branches.iter() {
                        stack.push(when);
                        stack.push(then);
                    }
                }
                Self::ScalarSubquery(s) | Self::Exists { subquery: s, .. } => f(s)?,
                Self::InSubquery { expr, subquery, .. } => {
                    stack.push(expr);
                    f(subquery)?;
                }
                Self::RowInSubquery { row, subquery, .. }
                | Self::RowCmpSubquery { row, subquery, .. } => {
                    stack.extend(row.iter());
                    f(subquery)?;
                }
            }
        }
        Ok(())
    }
}
