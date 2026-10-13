//! A PL/pgSQL variable a query names bare where a column the query can
//! see has the same name. PostgreSQL 18.6 refuses the reference as
//! ambiguous (its `plpgsql.variable_conflict` defaults to `error`) rather
//! than read either; substituting the variable would answer silently with
//! another value than the column's.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, Statement};

use crate::Engine;

/// Whether a name is one of the body's variables.
pub(crate) type IsVariable<'v> = dyn Fn(&str) -> bool + 'v;

/// What finds the first variable a statement names ambiguously.
pub(crate) type Conflicts<'a> = dyn Fn(&Statement, &IsVariable<'_>) -> Option<String> + 'a;

impl Engine {
    /// [`Self::variable_conflict`] over this engine's catalog, for a trace.
    pub(crate) fn conflict_finder(
        &self,
    ) -> impl Fn(&Statement, &IsVariable<'_>) -> Option<String> + '_ {
        move |s, v| self.variable_conflict(s, v)
    }

    /// The first variable `stmt` names bare where a column it can see is
    /// called the same.
    pub(crate) fn variable_conflict(
        &self,
        stmt: &Statement,
        is_var: &IsVariable<'_>,
    ) -> Option<String> {
        let at = Scope {
            cat: self.active_catalog(),
            is_var,
        };
        match stmt.clone() {
            Statement::Select(mut s) => at.select(&mut s, &[]),
            Statement::Insert(mut i) => {
                let rows = i.rows.iter_mut().flatten();
                let source = i.select_source.as_deref_mut();
                at.exprs(rows, &[]).or_else(|| at.select(source?, &[]))
            }
            Statement::Update(mut u) => {
                let cols = at.table(&u.table, u.table_qualified);
                let set = u.assignments.iter_mut().map(|(_, e)| e);
                at.exprs(set.chain(u.where_.as_mut()), &cols)
            }
            Statement::Delete(mut d) => {
                let cols = at.table(&d.table, d.table_qualified);
                at.exprs(d.where_.as_mut(), &cols)
            }
            _ => None,
        }
    }
}

struct Scope<'c, 'v> {
    cat: &'c spg_storage::Catalog,
    is_var: &'c IsVariable<'v>,
}

impl Scope<'_, '_> {
    fn table(&self, name: &str, qualified: bool) -> Vec<String> {
        let Some(t) = self.cat.get_written(name, qualified) else {
            return Vec::new();
        };
        t.schema().columns.iter().map(|c| c.name.clone()).collect()
    }

    /// A SELECT's variables, the columns of its FROM and `outer`'s in view.
    fn select(&self, s: &mut SelectStatement, outer: &[String]) -> Option<String> {
        let mut cols = outer.to_vec();
        if let Some(from) = &mut s.from {
            let items = core::iter::once(&mut from.primary)
                .chain(from.joins.iter_mut().map(|j| &mut j.table));
            for t in items {
                let typing = crate::describe_sample::Typing::Static;
                let of = crate::describe::relation_columns(t, self.cat, typing, &[], 0);
                cols.extend(of.into_iter().flatten().map(|c| c.name));
                if let Some(sub) = t.lateral_subquery.as_deref_mut()
                    && let Some(found) = self.select(sub, &[])
                {
                    return Some(found);
                }
            }
        }
        let items = s.items.iter_mut().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let ons = s
            .from
            .iter_mut()
            .flat_map(|f| f.joins.iter_mut())
            .filter_map(|j| j.on.as_mut());
        let rest = s
            .where_
            .iter_mut()
            .chain(s.group_by.iter_mut().flatten())
            .chain(s.having.as_mut());
        let order = s.order_by.iter_mut().map(|o| &mut o.expr);
        if let Some(found) = self.exprs(items.chain(ons).chain(rest).chain(order), &cols) {
            return Some(found);
        }
        s.unions.iter_mut().find_map(|(_, u)| self.select(u, outer))
    }

    /// The first bare reference in `exprs` to a variable that `cols` has
    /// too, its subqueries seeing `cols` as well as their own.
    fn exprs<'e>(
        &self,
        exprs: impl IntoIterator<Item = &'e mut Expr>,
        cols: &[String],
    ) -> Option<String> {
        let found: RefCell<Option<String>> = RefCell::new(None);
        for e in exprs {
            let _ = e.for_each_node_mut(
                &mut |n| {
                    if let Expr::Column(c) = n
                        && c.qualifier.is_none()
                        && (self.is_var)(&c.name)
                        && cols.iter().any(|k| k.eq_ignore_ascii_case(&c.name))
                    {
                        found.borrow_mut().get_or_insert_with(|| c.name.clone());
                    }
                    Ok::<(), ()>(())
                },
                &mut |sub| {
                    if found.borrow().is_none() {
                        *found.borrow_mut() = self.select(sub, cols);
                    }
                    Ok(())
                },
            );
            if found.borrow().is_some() {
                break;
            }
        }
        found.into_inner()
    }
}
