//! What is rewritten where: each statement MySQL gives a string to, and
//! the columns of the FROM items an expression reads.

use alloc::vec::Vec;

use spg_sql::ast::{Cte, Expr, OnConflictAction, SelectItem, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlBinary};

use super::Scope;

/// One FROM item's columns. A query's output that is no column of its own
/// FROM is an expression, which is never read quietly.
pub(super) fn item_columns(cat: &Catalog, t: &TableRef, ctes: &[&Cte]) -> Vec<ColumnSchema> {
    let typing = crate::describe_sample::Typing::Static;
    let mut cols = crate::describe::relation_columns(t, cat, typing, ctes, 0).unwrap_or_default();
    let body = t.lateral_subquery.as_deref().or_else(|| {
        let cte = ctes.iter().find(|c| c.name == t.name)?;
        cte.body.as_select()
    });
    let Some(body) = body.filter(|b| b.items.len() == cols.len()) else {
        return cols;
    };
    for (c, i) in cols.iter_mut().zip(&body.items) {
        let computed =
            matches!(i, SelectItem::Expr { expr, .. } if !matches!(expr, Expr::Column(_)));
        match c.ty {
            DataType::Text if computed => c.ty = DataType::Varchar(0),
            DataType::Bytes if computed => {
                c.mysql_binary = Some(MysqlBinary {
                    len: 0,
                    fixed: false,
                });
            }
            _ => {}
        }
    }
    cols
}

/// The casts of `stmt`'s strings that stand where MySQL takes a number.
pub(crate) fn rewrite(stmt: &mut Statement, cat: &Catalog) {
    let none = Scope {
        cat,
        cols: &[],
        ctes: &[],
    };
    let of = |table: &str, qualified: bool| {
        let t = cat.get_written(table, qualified);
        Scope {
            cols: t.map_or(&[], |t| t.schema().columns.as_slice()),
            ..none
        }
    };
    match stmt {
        Statement::Select(s) => none.select(s),
        Statement::Explain(x) => rewrite(&mut x.inner, cat),
        Statement::CreateMaterializedView(m) if m.as_plain_table => none.select(&mut m.body),
        Statement::Insert(i) => {
            i.rows.iter_mut().flatten().for_each(|e| none.rewrite(e));
            if let Some(q) = &mut i.select_source {
                none.select(q);
            }
            if let Some(OnConflictAction::Update { assignments, .. }) =
                i.on_conflict.as_mut().map(|c| &mut c.action)
            {
                let target = of(&i.table, i.table_qualified);
                assignments.iter_mut().for_each(|(_, e)| target.rewrite(e));
            }
        }
        Statement::Update(u) => {
            let target = of(&u.table, u.table_qualified);
            u.assignments
                .iter_mut()
                .for_each(|(_, e)| target.rewrite(e));
            u.where_.iter_mut().for_each(|e| target.truth(e));
        }
        Statement::Delete(d) => {
            let target = of(&d.table, d.table_qualified);
            d.where_.iter_mut().for_each(|e| target.truth(e));
        }
        _ => {}
    }
}
