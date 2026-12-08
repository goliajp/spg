//! A COLLATE over an operand whose type takes none, in an INSERT, UPDATE
//! or DELETE: PostgreSQL 18.6 refuses the type (42804) before it looks the
//! collation's name up, as it does in a SELECT.

use alloc::boxed::Box;

use spg_sql::ast::{Expr, SelectItem, Statement};
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

/// The type refusal of the first such COLLATE in `stmt`, at its keyword.
pub(crate) fn refused_first(engine: &Engine, stmt: &Statement) -> Result<(), EngineError> {
    let (table, exprs): (&str, alloc::vec::Vec<&Expr>) = match stmt {
        Statement::Insert(i) => {
            // its query's other type errors are its own, reported where they were
            if let Some(s) = &i.select_source {
                let cat = engine.active_catalog();
                let typed = crate::operand_types::check(
                    s,
                    &crate::select::from_columns(cat, s),
                    cat,
                    false,
                );
                if let Err(e) = typed
                    && alloc::format!("{e}").contains("collations are not supported by type")
                {
                    return Err(e);
                }
            }
            let rows = i.rows.iter().flatten();
            (
                &i.table,
                rows.chain(returning(i.returning.as_deref())).collect(),
            )
        }
        Statement::Update(u) => {
            let set = u.assignments.iter().map(|(_, e)| e);
            let rest = u.where_.iter().chain(returning(u.returning.as_deref()));
            (&u.table, set.chain(rest).collect())
        }
        Statement::Delete(d) => {
            let rest = returning(d.returning.as_deref());
            (&d.table, d.where_.iter().chain(rest).collect())
        }
        _ => return Ok(()),
    };
    let cat = engine.active_catalog();
    let cols: &[ColumnSchema] = engine
        .table_key(table)
        .and_then(|k| cat.get(&k))
        .map_or(&[], |t| t.schema().columns.as_slice());
    for e in exprs {
        e.for_each_node(
            &mut |n| match n {
                Expr::Collate { expr, token, .. } => {
                    match crate::describe::describe_expr_type(expr, cols) {
                        Some(ty) if !crate::collate::is_collatable(&ty) => Err(EngineError::At {
                            token: *token,
                            inner: Box::new(crate::collate::not_collatable_error(
                                &crate::conversions::pg_type_name_for_error(ty),
                            )),
                        }),
                        _ => Ok(()),
                    }
                }
                _ => Ok(()),
            },
            &mut |_| Ok(()),
        )?;
    }
    Ok(())
}

fn returning(items: Option<&[SelectItem]>) -> impl Iterator<Item = &Expr> {
    items.unwrap_or_default().iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    })
}
