//! A write a row trigger's body makes waits until the statement's rows
//! are written, but what it reads of the statement's own table must be the
//! table as PostgreSQL shows it at that moment: each row before the firing
//! one, through the trigger's reader. So those reads are answered as the
//! write is put off, and the write carries their answers.

use spg_sql::ast::{Expr, Literal, SelectStatement, Statement};

use super::{BodyCtx, DeferredEmbeddedStmt, ForQueryResolver, TriggerError};

/// `stmt`, a write the body makes, put off until the statement's rows are
/// written, with its reads of the firing table answered now.
pub(super) fn put_off(
    ctx: &BodyCtx<'_>,
    mut stmt: Statement,
) -> Result<DeferredEmbeddedStmt, TriggerError> {
    if let Some(check) = ctx.put_off_check {
        check(&stmt)?;
    }
    if let Some(run) = ctx.for_query_resolver {
        answer_reads_of(ctx.table_name, run, &mut stmt)?;
    }
    Ok(DeferredEmbeddedStmt {
        function: ctx.function.into(),
        stmt,
        reading: crate::replay_mode::reading(),
    })
}

/// `stmt` with each read of `table` in it answered through `run`.
fn answer_reads_of(
    table: &str,
    run: &ForQueryResolver<'_>,
    stmt: &mut Statement,
) -> Result<(), TriggerError> {
    let bare = spg_sql::namespace::bare_of(table);
    let reads = |q: &SelectStatement| {
        let text = alloc::format!("{q}");
        spg_sql::lexer::tokenize(&text)
            .unwrap_or_default()
            .iter()
            .any(|t| matches!(t, spg_sql::lexer::Token::Ident(n) if n.eq_ignore_ascii_case(bare)))
    };
    // a reader that cannot show the table as it is now refuses, and the
    // read is left to run with the write, as it did
    let refused =
        |e: &TriggerError| matches!(e, TriggerError::Sql { sqlstate, .. } if sqlstate == "0A000");
    let rows = |q: &SelectStatement| match run(&Statement::Select(q.clone())) {
        Ok((_, r)) => Ok(Some(r)),
        Err(e) if refused(&e) => Ok(None),
        Err(e) => Err(e),
    };
    let literal = |v| {
        crate::substitute::value_to_literal_expr_permissive(v)
            .unwrap_or(Expr::Literal(Literal::Null))
    };
    let mut answer = |e: &mut Expr| -> Result<(), TriggerError> {
        let answered = match e {
            Expr::ScalarSubquery(q) if reads(q) => {
                let Some(rows) = rows(q)? else { return Ok(()) };
                let first = rows.into_iter().next().and_then(|r| r.into_iter().next());
                literal(first.unwrap_or(spg_storage::Value::Null))
            }
            Expr::Exists { subquery, negated } if reads(subquery) => {
                let Some(rows) = rows(subquery)? else {
                    return Ok(());
                };
                Expr::Literal(Literal::Bool(rows.is_empty() == *negated))
            }
            Expr::InSubquery {
                expr,
                subquery,
                negated,
            } if reads(subquery) => {
                let Some(rows) = rows(subquery)? else {
                    return Ok(());
                };
                let list = rows.into_iter().filter_map(|r| r.into_iter().next());
                Expr::InList {
                    expr: expr.clone(),
                    list: list.map(literal).collect(),
                    negated: *negated,
                }
            }
            _ => return Ok(()),
        };
        *e = answered;
        Ok(())
    };
    let mut each = |e: &mut Expr| e.for_each_node_mut(&mut answer, &mut |_| Ok(()));
    match stmt {
        Statement::Insert(i) => {
            if let Some(src) = i.select_source.as_deref().filter(|q| reads(q))
                && let Some(answered) = rows(src)?
            {
                i.rows = answered
                    .into_iter()
                    .map(|r| r.into_iter().map(literal).collect())
                    .collect();
                i.select_source = None;
            }
            i.rows.iter_mut().flatten().try_for_each(&mut each)
        }
        Statement::Update(u) => {
            u.assignments
                .iter_mut()
                .map(|(_, e)| e)
                .try_for_each(&mut each)?;
            u.where_.iter_mut().try_for_each(&mut each)
        }
        Statement::Delete(d) => d.where_.iter_mut().try_for_each(&mut each),
        _ => Ok(()),
    }
}
