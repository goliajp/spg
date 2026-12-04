//! `char(n) IN (SELECT <text>)`, as PostgreSQL 18.6 resolves it: the
//! comparison is `bpchar = text`, text's operator, so the char needle is
//! cast to text and the subquery's trailing blanks count. A subquery that
//! runs first becomes a list of constants, and a list compares in the
//! needle's type, bpchar, blind to those blanks; so the needle takes its
//! cast here, while the FROM's columns still say what it is.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Cte, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::Engine;
use crate::describe::{Typing, describe_expr_type, describe_select_columns, from_namespace};

impl Engine {
    /// Casts to text the char(n) needle of every `IN (SELECT …)` whose
    /// subquery gives text, in the select list, WHERE and HAVING of `stmt`.
    pub(crate) fn bpchar_needles_as_text(&self, stmt: &mut SelectStatement) {
        let has_subquery = |e: &Expr| e.for_each_subquery(&mut |_| Err(())).is_err();
        let in_items = stmt.items.iter().any(|i| match i {
            SelectItem::Expr { expr, .. } => has_subquery(expr),
            _ => false,
        });
        if self.sess().speaks_mysql
            || !(in_items
                || [&stmt.where_, &stmt.having]
                    .into_iter()
                    .flatten()
                    .any(has_subquery))
        {
            return;
        }
        let cat = self.active_catalog();
        // out of the statement while they change, so its FROM can be read
        let mut items = core::mem::take(&mut stmt.items);
        let mut where_ = stmt.where_.take();
        let mut having = stmt.having.take();
        let ctes: Vec<&Cte> = stmt.ctes.iter().collect();
        if let Some((ns, _)) = from_namespace(stmt, cat, Typing::Static, &ctes, 0) {
            let mut visit = |e: &mut Expr| cast_needles(e, &ns, cat, &ctes);
            for i in &mut items {
                if let SelectItem::Expr { expr, .. } = i {
                    visit(expr);
                }
            }
            where_.iter_mut().chain(having.iter_mut()).for_each(visit);
        }
        stmt.items = items;
        stmt.where_ = where_;
        stmt.having = having;
    }

    /// The same for the WHERE of an UPDATE or DELETE of `table`, whose
    /// columns are the needle's scope.
    pub(crate) fn bpchar_needles_in_dml(&self, table: &str, qualified: bool, w: Option<&mut Expr>) {
        let cat = self.active_catalog();
        if let Some(w) = w.filter(|_| !self.sess().speaks_mysql)
            && let Some(t) = cat.get_written(table, qualified)
        {
            cast_needles(w, &t.schema().columns, cat, &[]);
        }
    }
}

fn cast_needles(e: &mut Expr, ns: &[ColumnSchema], cat: &Catalog, ctes: &[&Cte]) {
    let _ = e.for_each_node_mut(
        &mut |n| {
            cast_needle(n, ns, cat, ctes);
            Ok::<(), ()>(())
        },
        &mut |_| Ok(()),
    );
}

fn cast_needle(n: &mut Expr, ns: &[ColumnSchema], cat: &Catalog, ctes: &[&Cte]) {
    let Expr::InSubquery { expr, subquery, .. } = n else {
        return;
    };
    let gives_text = || {
        let cols = describe_select_columns(subquery, cat, Typing::Static, ctes, 1);
        cols.len() == 1 && cols[0].ty == DataType::Text
    };
    if matches!(describe_expr_type(expr, ns), Some(DataType::Char(_))) && gives_text() {
        let needle = core::mem::replace(&mut **expr, Expr::Literal(Literal::Null));
        **expr = Expr::Cast {
            expr: Box::new(needle),
            target: CastTarget::Text,
        };
    }
}
