//! The argument expressions a FROM item's function call carries: a table
//! function, `unnest`, `generate_series`, `ROWS FROM`, the `json_each`
//! family and `JSON_TABLE`.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement, TableRef};

fn items(stmt: &SelectStatement) -> impl Iterator<Item = &TableRef> {
    stmt.from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

fn args(t: &TableRef) -> impl Iterator<Item = &Expr> {
    let calls = t.table_fn_call.iter().flat_map(|c| c.1.iter());
    let series = t.generate_series_args.iter().flatten();
    let rows_from = t.rows_from.iter().flatten().flat_map(|(_, a)| a.iter());
    let json_table = t
        .json_table
        .iter()
        .flat_map(|j| core::iter::once(&*j.doc).chain(j.passing.iter().map(|(_, e)| e)));
    calls
        .chain(series)
        .chain(rows_from)
        .chain(t.unnest_expr.as_deref())
        .chain(t.jsonb_each_text_arg.as_ref().map(|(_, e)| &**e))
        .chain(json_table)
        .chain(t.xml_table.iter().flat_map(|x| x.exprs()))
}

/// Every FROM-position call argument.
pub(crate) fn all(stmt: &SelectStatement) -> impl Iterator<Item = &Expr> {
    items(stmt).flat_map(args)
}

/// Whether any FROM-position call's argument holds a subquery.
pub(crate) fn have_subquery(stmt: &SelectStatement) -> bool {
    items(stmt)
        .flat_map(args)
        .any(crate::subquery::expr_has_subquery)
}

/// Every FROM-position call argument, to resolve in place.
pub(crate) fn all_mut(stmt: &mut SelectStatement) -> Vec<&mut Expr> {
    let mut out = Vec::new();
    let Some(from) = stmt.from.as_mut() else {
        return out;
    };
    for t in core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
    {
        if let Some(c) = t.table_fn_call.as_mut() {
            out.extend(c.1.iter_mut());
        }
        out.extend(t.generate_series_args.iter_mut().flatten());
        out.extend(
            t.rows_from
                .iter_mut()
                .flatten()
                .flat_map(|(_, a)| a.iter_mut()),
        );
        out.extend(t.unnest_expr.as_deref_mut());
        out.extend(t.jsonb_each_text_arg.as_mut().map(|(_, e)| &mut **e));
        if let Some(j) = t.json_table.as_mut() {
            out.push(&mut j.doc);
            out.extend(j.passing.iter_mut().map(|(_, e)| e));
        }
        out.extend(t.xml_table.iter_mut().flat_map(|x| x.exprs_mut()));
    }
    out
}

/// Every FROM-position call of `stmt` and of each statement nested in it,
/// as its name and arguments: the call is no expression the statement
/// walks see.
pub(crate) fn each_call_mut(
    stmt: &mut SelectStatement,
    f: &mut dyn FnMut(&mut (alloc::string::String, Vec<Expr>)) -> Result<(), crate::EngineError>,
) -> Result<(), crate::EngineError> {
    for c in &mut stmt.ctes {
        if let spg_sql::ast::CteBody::Select(b) = &mut c.body {
            each_call_mut(b, f)?;
        }
    }
    for (_, p) in &mut stmt.unions {
        each_call_mut(p, f)?;
    }
    let from = stmt.from.iter_mut();
    let items = from.flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    for t in items {
        if let Some(call) = t.table_fn_call.as_deref_mut() {
            f(call)?;
        }
        if let Some(b) = t.lateral_subquery.as_deref_mut() {
            each_call_mut(b, f)?;
        }
    }
    // and in the FROM of a subquery in an expression
    crate::substitute::walk_select_exprs_mut(stmt, &mut |e| {
        e.for_each_node_mut(&mut |_| Ok(()), &mut |sub| each_call_mut(sub, f))
    })
}
