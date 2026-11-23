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
    fn is_attribute_call(
        &self,
        items: &[(String, Item)],
        c: &ColumnName,
        consulted: &core::cell::Cell<bool>,
    ) -> bool {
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
            if !i.eq_ignore_ascii_case(q) || column {
                return false;
            }
            consulted.set(true);
            self.takes(item, &c.name)
        })
    }

    /// `f(x)` where `x` is a FROM item's row with a column `f` and no
    /// function `f` takes it: PostgreSQL 18.6 reads it as the column `x.f`.
    fn field_call(
        &self,
        items: &[(String, Item)],
        e: &Expr,
        consulted: &core::cell::Cell<bool>,
    ) -> Option<ColumnName> {
        let Expr::FunctionCall {
            name,
            args,
            syntax: CallSyntax::Written,
        } = e
        else {
            return None;
        };
        let [Expr::Column(arg)] = args.as_slice() else {
            return None;
        };
        if arg.qualifier.is_some() || spg_sql::namespace::is_qualified(name) {
            return None;
        }
        // a bare name is a column first, and the row only when no item has that column
        let cols_of = |item: &Item| match item {
            Item::Row(_, cols) | Item::Derived(cols) => Some(cols.clone()),
            Item::Value(_) => None,
        };
        let is_column = items
            .iter()
            .filter_map(|(_, i)| cols_of(i))
            .any(|cols| cols.iter().any(|k| k.eq_ignore_ascii_case(&arg.name)));
        let (item_name, item) = items
            .iter()
            .find(|(i, _)| i.eq_ignore_ascii_case(&arg.name))?;
        let cols = cols_of(item)?;
        if is_column || !cols.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            return None;
        }
        consulted.set(true);
        if self.takes(item, name) || builtin_takes_a_row(name) {
            return None;
        }
        Some(ColumnName {
            token: arg.token,
            qualifier: Some(item_name.clone()),
            name: name.clone(),
        })
    }

    /// Each `x.f` of a SELECT that names no column of `x` but a function,
    /// as `f(x)`, and each `f(x)` no function takes, as `x.f`. Whether the
    /// answer depended on the functions there are, which a later CREATE or
    /// DROP FUNCTION changes: a cached plan may not keep it.
    pub(crate) fn resolve_attribute_calls(&self, stmt: &mut Statement) -> bool {
        let Statement::Select(s) = stmt else {
            return false;
        };
        let items = self.known_items(s);
        if items.is_empty() {
            return false;
        }
        let consulted = core::cell::Cell::new(false);
        let mut call = |e: &mut Expr| {
            crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
                if let Some(field) = self.field_call(&items, n, &consulted) {
                    *n = Expr::Column(field);
                    return true;
                }
                let Expr::Column(c) = n else {
                    return false;
                };
                let (Some(q), true) = (
                    c.qualifier.clone(),
                    self.is_attribute_call(&items, c, &consulted),
                ) else {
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
        consulted.get()
    }
}

/// Whether a built-in `name` can be called on one row of a table: an overload
/// whose single argument is `record` or a pseudo-type taking any value. A
/// row casts implicitly to nothing else, so `upper(t)` takes no row.
/// Whether a built-in `name` takes arguments `given`: a row (`None`) where
/// it takes a row type, and a value of a known type (`Some(oid)`, 0 for an
/// unknown literal) where it takes that type, any type, or one the value
/// casts to implicitly. A parameter past the last is read as the last (a
/// VARIADIC one). A name with no overload of that many arguments is left
/// to the call's own checks.
pub(crate) fn builtin_takes_args(name: &str, given: &[Option<i64>]) -> bool {
    const TAKES_A_ROW: [u32; 6] = [2249, 2276, 2283, 2776, 5077, 5079];
    // any, anyelement, anyarray, anynonarray, anyenum, anyrange, anymultirange,
    // and the anycompatible family
    const ANY: [u32; 11] = [
        2276, 2283, 2277, 2776, 3500, 3831, 4537, 5077, 5078, 5079, 5080,
    ];
    let fits = |want: u32, got: &Option<i64>| match got {
        None => TAKES_A_ROW.contains(&want),
        Some(0) => true,
        Some(oid) => {
            i64::from(want) == *oid
                || ANY.contains(&want)
                || (crate::casts::CASTS.iter())
                    .any(|(s, t, ctx, _)| s == oid && *t == i64::from(want) && *ctx == "i")
        }
    };
    let overloads = (crate::system_catalog::PG_PROC_FUNCS.iter())
        .filter(|(_, n, ..)| n.eq_ignore_ascii_case(name))
        .filter_map(|(oid, ..)| crate::system_catalog::proc_argtypes::proc_argtypes(*oid));
    let mut fits_any_arity = false;
    for types in overloads {
        let at = |i: usize| {
            types
                .get(i)
                .or_else(|| types.last().filter(|_| i >= types.len()))
        };
        if types.len() > given.len() || types.len() < given.len() && at(given.len()).is_none() {
            continue;
        }
        fits_any_arity = true;
        if (given.iter().enumerate()).all(|(i, g)| at(i).is_some_and(|t| fits(*t, g))) {
            return true;
        }
    }
    !fits_any_arity
}

pub(crate) fn builtin_takes_a_row(name: &str) -> bool {
    // record, "any", anyelement, anynonarray, anycompatible, anycompatiblenonarray
    const TAKES_A_ROW: [u32; 6] = [2249, 2276, 2283, 2776, 5077, 5079];
    crate::system_catalog::PG_PROC_FUNCS
        .iter()
        .filter(|(_, n, ..)| n.eq_ignore_ascii_case(name))
        .any(|(oid, ..)| {
            matches!(crate::system_catalog::proc_argtypes::proc_argtypes(*oid), Some([t]) if TAKES_A_ROW.contains(t))
        })
}
