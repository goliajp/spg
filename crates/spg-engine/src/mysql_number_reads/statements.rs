//! What is rewritten where: each statement MySQL gives a string to, and
//! the columns of the FROM items an expression reads.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, Expr, OnConflictAction, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlBinary};

use super::kind::Kind;
use super::{MysqlRowParam, Scope};

impl<'a> Scope<'a> {
    /// The columns of the FROM of `s`, then this scope's.
    pub(super) fn columns_of(&self, s: &SelectStatement, ctes: &[Cte]) -> Cow<'a, [ColumnSchema]> {
        let refs: Vec<&Cte> = ctes.iter().collect();
        crate::describe::columns::in_scope(s, self.cat, self.cols, &|t| {
            item_columns(self.cat, t, &refs)
        })
    }
}

/// One FROM item's columns. A query's output that is no column of its own
/// FROM is an expression, which is never read quietly.
pub(super) fn item_columns(cat: &Catalog, t: &TableRef, ctes: &[&Cte]) -> Vec<ColumnSchema> {
    typed_item_columns(cat, t, ctes, &[])
}

fn typed_item_columns(
    cat: &Catalog,
    t: &TableRef,
    ctes: &[&Cte],
    active: &[&SelectStatement],
) -> Vec<ColumnSchema> {
    let typing = crate::describe_sample::Typing::Static;
    let mut cols = crate::describe::relation_columns(t, cat, typing, ctes, 0).unwrap_or_default();
    let body = t.lateral_subquery.as_deref().or_else(|| {
        let cte = ctes.iter().find(|c| !t.qualified && c.name == t.name)?;
        cte.body.as_select()
    });
    let Some(body) = body.filter(|b| b.items.len() == cols.len()) else {
        return cols;
    };
    if active.iter().any(|&seen| core::ptr::eq(seen, body)) {
        return cols;
    }
    let mut active = active.to_vec();
    active.push(body);
    let inside = crate::describe::columns::in_scope(body, cat, &[], &|item| {
        typed_item_columns(cat, item, ctes, &active)
    });
    let at = super::hex_truths::Wide::new();
    let here = Scope {
        cat,
        cols: &inside,
        own: 0,
        ctes: &[],
        params: &[],
        at: &at,
        cond: false,
    };
    for (c, i) in cols.iter_mut().zip(&body.items) {
        let SelectItem::Expr { expr, .. } = i else {
            continue;
        };
        if matches!(expr, Expr::Column(_)) {
            continue;
        }
        if here.kind(expr) == Some(Kind::Binary) || c.ty == DataType::Bytes {
            c.ty = DataType::Bytes;
            c.mysql_binary = Some(MysqlBinary {
                len: 0,
                fixed: false,
            });
        } else if c.ty == DataType::Text {
            c.ty = DataType::Varchar(0);
        }
    }
    cols
}

/// The casts of `stmt`'s strings that stand where MySQL takes a number.
pub(crate) fn rewrite(
    stmt: &mut Statement,
    cat: &Catalog,
    params: &[MysqlRowParam<'_>],
    bind_projected_rows: bool,
) {
    let at = super::hex_truths::Wide::new();
    let none = Scope {
        cat,
        cols: &[],
        own: 0,
        ctes: &[],
        params,
        at: &at,
        cond: false,
    };
    let of = |table: &str, qualified: bool| {
        let t = cat.get_written(table, qualified);
        let cols = t.map_or(&[][..], |t| t.schema().columns.as_slice());
        Scope {
            cols,
            own: cols.len(),
            ..none
        }
    };
    match stmt {
        Statement::Select(s) => none.select(s, bind_projected_rows),
        Statement::Explain(x) => rewrite(&mut x.inner, cat, params, false),
        Statement::CreateMaterializedView(m) if m.as_plain_table => none.select(&mut m.body, false),
        Statement::Insert(i) => {
            crate::mysql_invisible::name_columns(i, cat);
            let target = of(&i.table, i.table_qualified);
            for row in &mut i.rows {
                for (n, e) in row.iter_mut().enumerate() {
                    let col = match &i.columns {
                        None => target.cols.get(n),
                        Some(names) => names.get(n).and_then(|c| target.named(c)),
                    };
                    none.given(e, col);
                    none.rewrite(e);
                }
            }
            if let Some(q) = &mut i.select_source {
                none.select(q, false);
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
            for (c, e) in &mut u.assignments {
                target.given(e, target.named(c));
                target.rewrite(e);
            }
            if let Some(e) = &mut u.where_ {
                super::zero_nulls::rewrite_target(e, target.cols);
                target.truth(e);
            }
        }
        Statement::Delete(d) => {
            let target = of(&d.table, d.table_qualified);
            if let Some(e) = &mut d.where_ {
                super::zero_nulls::rewrite_target(e, target.cols);
                target.truth(e);
            }
        }
        Statement::SetUserVars(vars, _) if !crate::replay_mode::older_release() => {
            vars.iter_mut().for_each(|(_, e)| none.rewrite(e));
        }
        _ => {}
    }
}
