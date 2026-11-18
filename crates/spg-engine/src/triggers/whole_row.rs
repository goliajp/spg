//! A trigger's whole NEW or OLD as a value: a record with the table's
//! field names, or NULL where the event has no such row.

use super::*;

/// A bare `NEW` / `OLD`: the row as `row(column => value, …)`, which
/// evaluates to a record carrying the names.
pub(super) fn whole_row(
    expr: &Expr,
    (new_row, old_row): (Option<&Row<'static>>, Option<&Row<'static>>),
    columns: &[ColumnSchema],
) -> Option<Expr> {
    let Expr::Column(c) = expr else {
        return None;
    };
    let row = match () {
        _ if c.qualifier.is_some() => return None,
        _ if c.name.eq_ignore_ascii_case("new") => new_row,
        _ if c.name.eq_ignore_ascii_case("old") => old_row,
        _ => return None,
    };
    let Some(r) = row else {
        return Some(Expr::Literal(spg_sql::ast::Literal::Null));
    };
    let field = |(pos, col): (usize, &ColumnSchema)| Expr::NamedArg {
        name: col.name.clone(),
        expr: alloc::boxed::Box::new(value_to_literal_expr(
            columns,
            pos,
            r.values.get(pos).cloned().unwrap_or(Value::Null),
        )),
    };
    Some(Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Written,
        name: String::from("row"),
        args: columns.iter().enumerate().map(field).collect(),
    })
}

/// An expression of an embedded statement with NEW, OLD and the body's
/// variables as literals.
pub(super) fn statement_expr(
    e: &mut Expr,
    (new_row, old_row): (Option<&Row<'static>>, Option<&Row<'static>>),
    locals: &BTreeMap<String, Value>,
    columns: &[ColumnSchema],
) -> Result<(), EvalError> {
    records::check_fields(e, locals)?;
    // inside a subquery too (`(SELECT count(*) FROM t WHERE a > x)`)
    let mut failed = None;
    super::substitute_locals_visiting(e, locals, &mut |n| {
        if failed.is_none()
            && let Err(err) =
                super::subquery_nodes::substitute(n, (new_row, old_row), locals, columns)
        {
            failed = Some(err);
        }
    });
    if let Some(err) = failed {
        return Err(err);
    }
    substitute_new_old(e, new_row, old_row, columns)
}
