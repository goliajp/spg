//! A grouped statement matches its grouping keys by how they are written,
//! so `lj.val` beside `GROUP BY val` is spelt as the key before the check
//! and the rewrite run. A subquery reads an outer key as the group's value,
//! but only where the name is the outer column's: the subquery's own FROM
//! resolves a name first. One in an aggregate's argument reads the input
//! rows, and keeps its references as written.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

use crate::EngineError;

mod bind;
pub(crate) use bind::Keys;

/// How a grouped statement's own columns are spelt. Over a single table
/// its own qualifier is dropped, as `lj.val` and `val` name one column
/// there; over a join a bare name only one item has takes that item's
/// qualifier, as the join's own columns are qualified.
#[derive(Clone, Copy)]
pub(crate) struct Spelling<'a> {
    // over a join the qualifier is what tells two `id`s apart
    own: Option<&'a str>,
    columns: &'a [ColumnSchema],
    // a column is spelt as its table has it, whatever case it is written in
    mysql: bool,
}

impl<'a> Spelling<'a> {
    pub(crate) fn of(
        stmt: &'a SelectStatement,
        columns: &'a [ColumnSchema],
        mysql: bool,
    ) -> Option<Self> {
        let from = stmt.from.as_ref()?;
        let alias = from.primary.alias.as_deref().unwrap_or(&from.primary.name);
        let own = from.joins.is_empty().then_some(alias);
        Some(Self {
            own,
            columns,
            mysql,
        })
    }

    pub(crate) fn spell(&self, c: &ColumnName) -> ColumnName {
        let mut c = c.clone();
        if self.own.is_some() {
            if c.qualifier.as_deref() == self.own {
                c.qualifier = None;
            }
        } else if c.qualifier.is_none() {
            let mut owners = self
                .columns
                .iter()
                .filter_map(|sc| sc.name.strip_suffix(c.name.as_str())?.strip_suffix('.'));
            if let (Some(q), None) = (owners.next(), owners.next()) {
                c.qualifier = Some(String::from(q));
            }
        }
        if self.mysql {
            self.spell_case(&mut c);
        }
        c
    }

    fn spell_case(&self, c: &mut ColumnName) {
        let written = match &c.qualifier {
            Some(q) => alloc::format!("{q}.{}", c.name),
            None => c.name.clone(),
        };
        let stored = self.columns.iter().map(|sc| sc.name.as_str());
        if stored.clone().any(|n| n == written) {
            return;
        }
        let at = written.len() - c.name.len();
        let mut same = stored.filter(|n| n.eq_ignore_ascii_case(&written));
        if let Some(n) = same.next() {
            c.name = String::from(&n[at..]);
        }
    }

    fn spell_own(&self, e: &mut Expr) {
        let _ = e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n {
                    *c = self.spell(c);
                }
                Ok::<(), EngineError>(())
            },
            &mut |_| Ok(()),
        );
    }
}

/// `stmt` and its grouping keys with every reference of its own spelt as
/// `by` has it, or `None` for the statement when nothing changed.
pub(crate) fn align(
    stmt: &SelectStatement,
    mut group_exprs: Vec<Expr>,
    by: Option<Spelling<'_>>,
) -> (Option<SelectStatement>, Vec<Expr>) {
    let Some(by) = by else {
        return (None, group_exprs);
    };
    let respells = |e: &Expr| {
        let mut hit = false;
        let on_col = &mut |c: &ColumnName| hit |= by.spell(c) != *c;
        crate::expr_analysis::visit_expr_columns_and_subqueries(e, on_col, &mut |_| {});
        hit
    };
    if !top_exprs(stmt).chain(&group_exprs).any(respells) {
        return (None, group_exprs);
    }
    for g in &mut group_exprs {
        by.spell_own(g);
    }
    let mut out = stmt.clone();
    for item in &mut out.items {
        if let SelectItem::Expr { expr, alias } = item {
            let named = |e: &Expr| crate::from_names::output(e, by.mysql);
            let name = (by.mysql && alias.is_none()).then(|| named(expr));
            by.spell_own(expr);
            // MySQL names the item as it was written
            *alias = alias.take().or(name.filter(|n| *n != named(expr)));
        }
    }
    for e in (out.having.iter_mut()).chain(out.order_by.iter_mut().map(|o| &mut o.expr)) {
        by.spell_own(e);
    }
    (Some(out), group_exprs)
}

/// The select list, HAVING and ORDER BY: where a grouped statement reads.
fn top_exprs(stmt: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    items
        .chain(&stmt.having)
        .chain(stmt.order_by.iter().map(|o| &o.expr))
}
