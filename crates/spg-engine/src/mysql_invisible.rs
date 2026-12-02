//! INVISIBLE columns in a MySQL session, as MySQL 9.7 leaves them out: of
//! `*` and `t.*`, of what a NATURAL join shares, and of an INSERT that names
//! no columns. Anything that names one reads or writes it as any other.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, Cte, Expr, InsertStatement, SelectItem, SelectStatement, SrcToken, TableRef,
};
use spg_storage::{Catalog, ColumnSchema, Table};

pub(crate) fn visible(c: &ColumnSchema) -> bool {
    !c.mysql.as_ref().is_some_and(|m| m.invisible)
}

/// The names of `t`'s visible columns, when it has another.
fn listed(t: &Table) -> Option<Vec<String>> {
    let cols = &t.schema().columns;
    if cols.iter().all(visible) {
        return None;
    }
    let shown = cols.iter().filter(|c| visible(c));
    Some(shown.map(|c| c.name.clone()).collect())
}

fn item(t: &TableRef, cat: &Catalog, ctes: &[Cte]) -> Option<Vec<SelectItem>> {
    if !t.names_a_relation() || (!t.qualified && ctes.iter().any(|c| c.name == t.name)) {
        return None;
    }
    let names = listed(cat.get_written(&t.name, t.qualified)?)?;
    let qualifier = label(t);
    let column = |name: String| SelectItem::Expr {
        expr: Expr::Column(ColumnName {
            token: SrcToken::NONE,
            qualifier: Some(qualifier.clone()),
            name,
        }),
        alias: None,
    };
    Some(names.into_iter().map(column).collect())
}

fn label(t: &TableRef) -> String {
    let bare = || String::from(spg_sql::namespace::relname(&t.name));
    t.alias.clone().unwrap_or_else(bare)
}

/// Each star of `s` over a table with an invisible column, as its visible
/// ones. A USING or NATURAL join's `*` has a shape of its own.
pub(crate) fn expand(s: &mut SelectStatement, cat: &Catalog, ctes: &[Cte]) {
    let star = |i: &SelectItem| !matches!(i, SelectItem::Expr { .. });
    let Some(from) = (s.from.as_ref()).filter(|_| s.items.iter().any(star)) else {
        return;
    };
    let sources: Vec<(String, Option<Vec<SelectItem>>)> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .map(|t| (label(t), item(t, cat, ctes)))
        .collect();
    if sources.iter().all(|(_, cols)| cols.is_none()) {
        return;
    }
    let merges = crate::join_using::merges(from);
    let own = |(q, cols): &(String, Option<Vec<SelectItem>>)| {
        let whole = || alloc::vec![SelectItem::QualifiedWildcard(q.clone())];
        cols.clone().unwrap_or_else(whole)
    };
    s.items = (core::mem::take(&mut s.items).into_iter())
        .flat_map(|i| match &i {
            SelectItem::Wildcard if !merges => sources.iter().flat_map(own).collect(),
            SelectItem::QualifiedWildcard(q) => {
                let named = sources.iter().find(|(n, _)| n.eq_ignore_ascii_case(q));
                named.map_or_else(|| alloc::vec![i.clone()], own)
            }
            _ => alloc::vec![i],
        })
        .collect();
}

/// An INSERT that names no columns, as the one that names the visible ones.
pub(crate) fn name_columns(i: &mut InsertStatement, cat: &Catalog) {
    if i.columns.is_none() && i.rows.iter().all(|r| !r.is_empty()) {
        i.columns = cat
            .get_written(&i.table, i.table_qualified)
            .and_then(listed);
    }
}
