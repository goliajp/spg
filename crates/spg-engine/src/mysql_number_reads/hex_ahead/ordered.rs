use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectStatement};

pub(super) enum Event<'a> {
    Check(&'a ColumnName, &'a str),
    Child(&'a mut SelectStatement),
}

enum Work<'a> {
    Expand(&'a mut Expr, Option<&'a str>),
    Emit(Event<'a>),
}

pub(super) fn visit<'a, E>(
    expr: &'a mut Expr,
    clause: Option<&'a str>,
    mut event: impl FnMut(Event<'a>) -> Result<(), E>,
) -> Result<(), E> {
    let mut pending = alloc::vec![Work::Expand(expr, clause)];
    while let Some(work) = pending.pop() {
        match work {
            Work::Expand(expr, clause) => expand(&mut pending, expr, clause),
            Work::Emit(item) => event(item)?,
        }
    }
    Ok(())
}

fn expand<'a>(pending: &mut Vec<Work<'a>>, expr: &'a mut Expr, clause: Option<&'a str>) {
    use Work::Expand;
    match expr {
        Expr::Literal(_) | Expr::Placeholder(_) => {}
        Expr::Column(column) => {
            if let Some(clause) = clause {
                pending.push(Work::Emit(Event::Check(column, clause)));
            }
        }
        Expr::NamedArg { expr, .. }
        | Expr::Collate { expr, .. }
        | Expr::Variadic(expr)
        | Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::FieldAccess { base: expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. }
        | Expr::Extract { source: expr, .. } => pending.push(Expand(expr, clause)),
        Expr::Binary { lhs, rhs, .. } => {
            pending.push(Expand(rhs, clause));
            pending.push(Expand(lhs, clause));
        }
        Expr::Like { expr, pattern, .. } => {
            pending.push(Expand(pattern, clause));
            pending.push(Expand(expr, clause));
        }
        Expr::UserOperator { left, right, .. } => {
            pending.push(Expand(right, clause));
            pending.extend(left.iter_mut().map(|e| Expand(e, clause)));
        }
        Expr::ArraySubscript { target, index } => {
            pending.push(Expand(index, clause));
            pending.push(Expand(target, clause));
        }
        Expr::ArraySlice { target, lo, hi } => {
            pending.extend(hi.iter_mut().chain(lo).map(|e| Expand(e, clause)));
            pending.push(Expand(target, clause));
        }
        Expr::AnyAll { expr, array, .. } => {
            pending.push(Expand(array, clause));
            pending.push(Expand(expr, clause));
        }
        Expr::FunctionCall { args, .. } | Expr::Array(args) => {
            pending.extend(args.iter_mut().rev().map(|e| Expand(e, clause)));
        }
        Expr::AggregateOrdered {
            call,
            order_by,
            filter,
            ..
        } => {
            pending.extend(filter.iter_mut().map(|e| Expand(e, clause)));
            pending.extend(
                order_by
                    .iter_mut()
                    .rev()
                    .map(|o| Expand(&mut o.expr, clause)),
            );
            pending.push(Expand(call, clause));
        }
        Expr::WindowFunction {
            args,
            partition_by,
            order_by,
            filter,
            ..
        } => {
            pending.extend(order_by.iter_mut().rev().map(|(e, _, _)| Expand(e, clause)));
            pending.extend(partition_by.iter_mut().rev().map(|e| Expand(e, clause)));
            pending.extend(filter.iter_mut().map(|e| Expand(e, clause)));
            pending.extend(args.iter_mut().rev().map(|e| Expand(e, clause)));
        }
        Expr::InList { expr, list, .. } => {
            pending.extend(list.iter_mut().rev().map(|e| Expand(e, clause)));
            pending.push(Expand(expr, clause));
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            pending.extend(else_branch.iter_mut().map(|e| Expand(e, clause)));
            for (when, then) in branches.iter_mut().rev() {
                pending.push(Expand(then, clause));
                pending.push(Expand(when, clause));
            }
            pending.extend(operand.iter_mut().map(|e| Expand(e, clause)));
        }
        Expr::ScalarSubquery(child)
        | Expr::Exists {
            subquery: child, ..
        } => {
            pending.push(Work::Emit(Event::Child(child)));
        }
        Expr::InSubquery { expr, subquery, .. } => {
            pending.push(Expand(expr, clause.map(|_| "IN/ALL/ANY subquery")));
            pending.push(Work::Emit(Event::Child(subquery)));
        }
        Expr::RowInSubquery { row, subquery, .. } | Expr::RowCmpSubquery { row, subquery, .. } => {
            pending.extend(row.iter_mut().rev().map(|e| Expand(e, clause)));
            pending.push(Work::Emit(Event::Child(subquery)));
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use spg_sql::ast::SelectItem;

    use super::*;

    #[test]
    fn checks_and_children_share_one_ordered_stream() {
        for (sql, trace) in [
            (
                "f(a, (SELECT b), c, (SELECT d))",
                &["a", "SELECT:b", "c", "SELECT:d"][..],
            ),
            (
                "f((SELECT d), c, (SELECT b), a)",
                &["SELECT:d", "c", "SELECT:b", "a"],
            ),
            (
                "CASE WHEN a > b THEN (SELECT c) WHEN d > e THEN f ELSE g END",
                &["a", "b", "SELECT:c", "d", "e", "f", "g"],
            ),
            ("a LIKE (SELECT b)", &["a", "SELECT:b"]),
            ("a IN (SELECT b)", &["SELECT:b", "a"]),
            ("(a, c) IN (SELECT b, d)", &["SELECT:b", "a", "c"]),
        ] {
            let mut expr = spg_sql::parser::parse_expression(sql).unwrap();
            let mut events = Vec::new();
            visit(&mut expr, Some("where clause"), |event| {
                let result: Result<(), ()> = Ok(());
                events.push(label(event));
                result
            })
            .unwrap();
            assert_eq!(events, trace, "{sql}");
        }
    }

    #[test]
    fn a_failure_stops_the_stream_at_its_position() {
        for (sql, expected) in [
            (
                "(SELECT a) + missing + (SELECT b)",
                &["SELECT:a", "missing"][..],
            ),
            ("missing + (SELECT a) + (SELECT b)", &["missing"]),
        ] {
            let mut expr = spg_sql::parser::parse_expression(sql).unwrap();
            let mut events = Vec::new();
            let result = visit(&mut expr, Some("where clause"), |event| {
                let name = label(event);
                let stop = name == "missing";
                events.push(name);
                if stop { Err(()) } else { Ok(()) }
            });
            assert_eq!(result, Err(()));
            assert_eq!(events, expected);
        }
    }

    fn label(event: Event<'_>) -> String {
        match event {
            Event::Check(column, _) => column.name.clone(),
            Event::Child(query) => {
                let SelectItem::Expr {
                    expr: Expr::Column(column),
                    ..
                } = &query.items[0]
                else {
                    panic!("{query:?}");
                };
                alloc::format!("SELECT:{}", column.name)
            }
        }
    }
}
