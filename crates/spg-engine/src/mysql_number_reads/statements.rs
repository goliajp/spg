//! What is rewritten where: each statement MySQL gives a string to, and
//! the columns of the FROM items an expression reads.

use alloc::vec::Vec;

use spg_sql::ast::{Cte, Expr, OnConflictAction, SelectItem, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlBinary};

use super::kind::Kind;
use super::{MysqlRowParam, Scope};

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
    let owned: Vec<Cte> = ctes.iter().map(|c| (*c).clone()).collect();
    let at = super::hex_truths::Wide::new(false);
    let outside = Scope {
        cat,
        cols: &[],
        own: 0,
        ctes: &owned,
        params: &[],
        at: &at,
    };
    let inside = outside.columns_of(body, &owned);
    let here = Scope {
        cols: &inside,
        ..outside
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
    rewrite_in(stmt, cat, params, bind_projected_rows, false);
}

/// [`rewrite`]; `shown`, the statement EXPLAIN shows.
fn rewrite_in(
    stmt: &mut Statement,
    cat: &Catalog,
    params: &[MysqlRowParam<'_>],
    bind_projected_rows: bool,
    shown: bool,
) {
    let at = super::hex_truths::Wide::new(shown);
    let none = Scope {
        cat,
        cols: &[],
        own: 0,
        ctes: &[],
        params,
        at: &at,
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
        Statement::Explain(x) => rewrite_in(&mut x.inner, cat, params, false, true),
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
            u.where_.iter_mut().for_each(|e| target.truth(e));
        }
        Statement::Delete(d) => {
            let target = of(&d.table, d.table_qualified);
            d.where_.iter_mut().for_each(|e| target.truth(e));
        }
        Statement::SetUserVars(vars, _) if !crate::replay_mode::older_release() => {
            vars.iter_mut().for_each(|(_, e)| none.rewrite(e));
        }
        _ => {}
    }
}
