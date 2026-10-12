//! `x.f`, where the FROM item `x` has no column `f` and `f` is a function
//! it can be given: PostgreSQL 18.6 reads it as `f(x)`, the function
//! applied to a table's row, or to a scalar function item's value
//! (`FROM t, abs(-a) AS f` answers `f.abs`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CallSyntax, ColumnName, Expr, SelectItem, SelectStatement, Statement, TableRef,
};

use crate::Engine;

/// A FROM item `x.f` may apply a function to.
enum Item {
    /// a scalar function's value, under its column's name
    Value(String),
    /// a table's row: the table's name and its columns
    Row(String, Vec<String>),
    /// a subquery's row, of no named type: its columns
    Derived(Vec<String>),
}

impl Engine {
    /// What a FROM item is for `x.f`, where that is known.
    fn item_kind(&self, t: &TableRef) -> Option<Item> {
        // a correlated call (`t, abs(-a) AS f`) is held as `SELECT * FROM` it
        let wrapped = t.lateral_subquery.as_deref().and_then(|q| {
            let from = q.from.as_ref().filter(|f| f.joins.is_empty())?;
            matches!(q.items.as_slice(), [SelectItem::Wildcard]).then_some(&from.primary)
        });
        if let Some(call) = wrapped.unwrap_or(t).table_fn_call.as_deref() {
            if self.returns_a_set(&call.0) {
                return None;
            }
            let bare = spg_sql::namespace::bare_of(&call.0);
            return Some(Item::Value(
                t.alias.clone().unwrap_or_else(|| String::from(bare)),
            ));
        }
        if let Some(q) = t.lateral_subquery.as_deref() {
            let named = |i: &SelectItem| match i {
                SelectItem::Expr { expr, alias } => alias
                    .clone()
                    .or_else(|| spg_sql::ast::figure_column_name(expr)),
                _ => None,
            };
            return q
                .items
                .iter()
                .map(named)
                .collect::<Option<Vec<_>>>()
                .map(Item::Derived);
        }
        let table = self.active_catalog().get(&t.name)?;
        let cols = table
            .schema()
            .columns
            .iter()
            .map(|c| c.name.clone())
            .collect();
        Some(Item::Row(
            String::from(spg_sql::namespace::bare_of(&t.name)),
            cols,
        ))
    }

    /// Whether `x.f` may call `name`: any function of that name for a value,
    /// one taking the table's row alone for a row.
    fn takes(&self, item: &Item, name: &str) -> bool {
        let user = self.active_catalog().functions_on_path(name);
        match item {
            Item::Value(_) => !user.is_empty() || crate::system_catalog::has_builtin_named(name),
            // a subquery's row is given to a function taking some row type,
            // which casts it
            Item::Derived(_) => user.iter().any(|f| {
                let input = spg_storage::signature::input_args(&f.args_repr);
                match spg_storage::function_arg_types(&input).as_slice() {
                    [t] => crate::plpgsql::row_type(self.active_catalog(), t).is_some(),
                    _ => false,
                }
            }),
            Item::Row(table, _) => user.iter().any(|f| {
                let input = spg_storage::signature::input_args(&f.args_repr);
                match spg_storage::function_arg_types(&input).as_slice() {
                    [t] => spg_sql::namespace::bare_of(crate::plpgsql::row_type_name(t))
                        .eq_ignore_ascii_case(table),
                    _ => false,
                }
            }),
        }
    }

    /// The FROM items `x.f` may name, by the name they go by.
    fn known_items(&self, s: &SelectStatement) -> Vec<(String, Item)> {
        let Some(from) = &s.from else {
            return Vec::new();
        };
        core::iter::once(&from.primary)
            .chain(from.joins.iter().map(|j| &j.table))
            .filter_map(|t| {
                let bare = spg_sql::namespace::bare_of(&t.name);
                let name = t.alias.clone().unwrap_or_else(|| String::from(bare));
                Some((name, self.item_kind(t)?))
            })
            .collect()
    }

    /// Whether `c` is `x.f` naming a function rather than a column of `x`.
    fn is_attribute_call(&self, items: &[(String, Item)], c: &ColumnName) -> bool {
        let Some(q) = &c.qualifier else {
            return false;
        };
        items.iter().any(|(i, item)| {
            let column = match item {
                Item::Value(v) => v.eq_ignore_ascii_case(&c.name),
                Item::Row(_, cols) | Item::Derived(cols) => {
                    cols.iter().any(|k| k.eq_ignore_ascii_case(&c.name))
                }
            };
            i.eq_ignore_ascii_case(q) && !column && self.takes(item, &c.name)
        })
    }

    /// Each `x.f` of a SELECT that names no column of `x` but a function,
    /// as `f(x)`.
    pub(crate) fn resolve_attribute_calls(&self, stmt: &mut Statement) {
        let Statement::Select(s) = stmt else {
            return;
        };
        let items = self.known_items(s);
        if items.is_empty() {
            return;
        }
        let mut call = |e: &mut Expr| {
            crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
                let Expr::Column(c) = n else {
                    return false;
                };
                let (Some(q), true) = (c.qualifier.clone(), self.is_attribute_call(&items, c))
                else {
                    return false;
                };
                *n = Expr::FunctionCall {
                    name: c.name.clone(),
                    args: alloc::vec![Expr::Column(ColumnName::bare(q))],
                    syntax: CallSyntax::Written,
                };
                true
            });
        };
        for item in &mut s.items {
            if let SelectItem::Expr { expr, .. } = item {
                call(expr);
            }
        }
        if let Some(w) = &mut s.where_ {
            call(w);
        }
        for o in &mut s.order_by {
            call(&mut o.expr);
        }
    }
}
