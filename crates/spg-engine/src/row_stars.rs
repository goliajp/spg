//! A row constructor's `t.*` entry is every column of `t`, as in
//! PostgreSQL 18.6: `ROW(u.*, 1)` over `u (a, b)` is `ROW(u.a, u.b, 1)`,
//! three fields, and `ROW(u.*) IS NULL` is true for a row of NULLs. The
//! parser marks the entry ([`spg_sql::ast::ROW_STAR`]); here, with the
//! tables a statement reads in hand, it is expanded, and a comparison of
//! two rows it was in compared entry by entry. One whose columns are not
//! known here stays the whole row, as it was read before.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectStatement, Statement, TableRef};
use spg_storage::Catalog;

/// The columns each FROM item a statement reads is named by.
pub(crate) type Scope = Vec<(String, Vec<String>)>;

/// Expand every row constructor's `t.*` in a SELECT, UPDATE or DELETE.
pub(crate) fn expand(cat: &Catalog, stmt: &mut Statement) {
    match stmt {
        Statement::Select(s) => select(cat, s, &[]),
        Statement::Update(u) => {
            let scope = target(cat, &u.table, u.alias.as_deref());
            let _ = crate::substitute::walk_update_exprs_mut(u, &mut |e| {
                expr(cat, e, &scope);
                Ok(())
            });
        }
        Statement::Delete(d) => {
            let scope = target(cat, &d.table, d.alias.as_deref());
            let _ = crate::substitute::walk_delete_exprs_mut(d, &mut |e| {
                expr(cat, e, &scope);
                Ok(())
            });
        }
        _ => {}
    }
}

/// [`expand`] over a view's body, which is stored expanded.
pub(crate) fn expand_select(cat: &Catalog, s: &mut SelectStatement) {
    select(cat, s, &[]);
}

fn target(cat: &Catalog, table: &str, alias: Option<&str>) -> Scope {
    let name = alias.unwrap_or_else(|| spg_sql::namespace::bare_of(table));
    columns_of(cat, table).map_or_else(Vec::new, |cols| alloc::vec![(String::from(name), cols)])
}

fn columns_of(cat: &Catalog, name: &str) -> Option<Vec<String>> {
    let t = cat.get(name)?;
    Some(t.schema().columns.iter().map(|c| c.name.clone()).collect())
}

/// A query's output names, when each has one.
fn outputs(q: &SelectStatement) -> Option<Vec<String>> {
    let named = |i: &spg_sql::ast::SelectItem| match i {
        spg_sql::ast::SelectItem::Expr { expr, alias } => alias
            .clone()
            .or_else(|| spg_sql::ast::figure_column_name(expr)),
        _ => None,
    };
    q.items.iter().map(named).collect()
}

/// What `t` names, as its FROM item lists it: a table's columns, a CTE's,
/// or a subquery's outputs when each has a name; `t (m, n)` renames them.
fn item(cat: &Catalog, t: &TableRef, ctes: &Scope) -> Option<(String, Vec<String>)> {
    let bare = spg_sql::namespace::bare_of(&t.name);
    let name = t.alias.clone().unwrap_or_else(|| String::from(bare));
    // a function in FROM, the parser's wrapper around one too
    if let Some((f, _)) = crate::table_fn_shape::function_item(t) {
        return Some((name, crate::table_fn_shape::item_columns_in(cat, f)?));
    }
    let mut cols = if let Some(q) = t.lateral_subquery.as_deref() {
        outputs(q)?
    } else if !crate::qualify::is_plain_relation_ref(t) {
        return None;
    } else if let Some((_, c)) = ctes.iter().find(|(n, _)| *n == t.name) {
        c.clone()
    } else {
        columns_of(cat, &t.name)?
    };
    for (c, renamed) in cols.iter_mut().zip(&t.unnest_column_aliases) {
        c.clone_from(renamed);
    }
    Some((name, cols))
}

fn select(cat: &Catalog, s: &mut SelectStatement, outer: &[(String, Vec<String>)]) {
    let ctes: Scope = (s.ctes.iter())
        .filter_map(|c| {
            let spg_sql::ast::CteBody::Select(q) = &c.body else {
                return None;
            };
            let cols = match c.column_overrides.as_slice() {
                [] => outputs(q)?,
                named => named.to_vec(),
            };
            Some((c.name.clone(), cols))
        })
        .collect();
    let mut scope: Scope = Vec::new();
    if let Some(from) = &s.from {
        let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        scope.extend(items.filter_map(|t| item(cat, t, &ctes)));
    }
    // a name the statement's own FROM gives hides an outer one
    scope.extend(outer.iter().cloned());
    // a WITH query, a FROM subquery and a set operation's other arm each
    // name their own `t`: expanded against their own FROM, not this one
    for cte in &mut s.ctes {
        let mut f = |e: &mut Expr| {
            expr(cat, e, outer);
            Ok(())
        };
        let _ = match &mut cte.body {
            spg_sql::ast::CteBody::Select(q) => {
                select(cat, q, outer);
                Ok(())
            }
            spg_sql::ast::CteBody::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut f),
            spg_sql::ast::CteBody::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut f),
            spg_sql::ast::CteBody::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut f),
            spg_sql::ast::CteBody::Merge(m) => crate::substitute::walk_merge_exprs_mut(m, &mut f),
        };
    }
    for item in &mut s.items {
        if let spg_sql::ast::SelectItem::Expr { expr: e, .. } = item {
            expr(cat, e, &scope);
        }
    }
    if let Some(from) = &mut s.from {
        from_item(cat, &mut from.primary, &scope);
        for j in &mut from.joins {
            from_item(cat, &mut j.table, &scope);
            if let Some(on) = &mut j.on {
                expr(cat, on, &scope);
            }
        }
    }
    let clauses = (s.where_.iter_mut())
        .chain(s.group_by.iter_mut().flatten())
        .chain(s.having.iter_mut())
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr));
    for e in clauses {
        expr(cat, e, &scope);
    }
    for n in crate::limit_expr::open_counts_mut(s) {
        expr(cat, n, &scope);
    }
    for (_, peer) in &mut s.unions {
        select(cat, peer, outer);
    }
}

fn from_item(cat: &Catalog, t: &mut TableRef, scope: &[(String, Vec<String>)]) {
    let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
        match slot {
            spg_sql::ast::FromSlot::Expr(e) => expr(cat, e, scope),
            spg_sql::ast::FromSlot::Select(sub) => select(cat, sub, scope),
        }
        Ok(())
    });
}

fn expr(cat: &Catalog, e: &mut Expr, scope: &[(String, Vec<String>)]) {
    // first each row's entries, then the comparisons of rows, which come
    // ahead of their rows in the walk
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n
                && name.eq_ignore_ascii_case("row")
                && args.iter().any(spg_sql::ast::is_row_star)
            {
                *args = args.drain(..).flat_map(|a| entry(a, scope)).collect();
            }
            Ok(())
        },
        &mut |sub| {
            select(cat, sub, scope);
            Ok(())
        },
    );
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            let each = match n {
                Expr::Binary { lhs, op, rhs } => row_args(lhs)
                    .zip(row_args(rhs))
                    .and_then(|(l, r)| spg_sql::ast::row_comparison(l, *op, r)),
                _ => None,
            };
            if let Some(each) = each {
                *n = each;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

/// The entries of a `ROW(...)` call; `None` for anything else. Two rows
/// left compared are ones a `t.*` was in, or a comparison the parser kept
/// whole, which comparing again keeps as it is.
fn row_args(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("row") && !args.iter().any(spg_sql::ast::is_row_star) =>
        {
            Some(args)
        }
        _ => None,
    }
}

/// A row entry as the fields it stands for: `t.*` as `t`'s columns where
/// `scope` names them, else the whole row `t`.
fn entry(a: Expr, scope: &[(String, Vec<String>)]) -> Vec<Expr> {
    if !spg_sql::ast::is_row_star(&a) {
        return alloc::vec![a];
    }
    let Expr::FunctionCall { mut args, .. } = a else {
        unreachable!("a row star is a call")
    };
    let whole = args.remove(0);
    let Expr::Column(c) = &whole else {
        return alloc::vec![whole];
    };
    match scope.iter().find(|(q, _)| q.eq_ignore_ascii_case(&c.name)) {
        Some((q, cols)) => cols
            .iter()
            .map(|col| {
                Expr::Column(ColumnName {
                    token: c.token.of_a_column(),
                    qualifier: Some(q.clone()),
                    name: col.clone(),
                })
            })
            .collect(),
        None => alloc::vec![whole],
    }
}

/// The read-only WITH queries of `s` whose outputs are all named (by its
/// column list where it has one).
pub(crate) fn ctes_of(s: &SelectStatement) -> Scope {
    (s.ctes.iter())
        .filter_map(|c| match &c.body {
            spg_sql::ast::CteBody::Select(q) => {
                let named = (!c.column_overrides.is_empty()).then(|| c.column_overrides.clone());
                Some((c.name.clone(), named.or_else(|| outputs(q))?))
            }
            _ => None,
        })
        .collect()
}

/// What `s`'s own FROM names, each item with its columns, a WITH query
/// one of `ctes`; `None` when an item names nothing this can list (a
/// missing table, a call, another query), which a caller takes as unknown.
pub(crate) fn from_scope(cat: &Catalog, s: &SelectStatement, ctes: &Scope) -> Option<Scope> {
    let Some(from) = &s.from else {
        return Some(Vec::new());
    };
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items.map(|t| item(cat, t, ctes)).collect()
}

/// Whether each column `e` reads is one the levels of `scopes` name, the
/// nearest first: a qualified one of that item, a bare one of exactly one
/// item at the first level that has it (two there are ambiguous), or a
/// bare item name, the whole row.
pub(crate) fn resolves(e: &Expr, scopes: &[&[(String, Vec<String>)]]) -> bool {
    let mut ok = true;
    crate::describe::walk_expr(e, &mut |n| {
        let Expr::Column(c) = n else {
            return;
        };
        let has = |cols: &Vec<String>| cols.iter().any(|k| k.eq_ignore_ascii_case(&c.name));
        let items = || scopes.iter().flat_map(|s| s.iter());
        ok &= match &c.qualifier {
            Some(q) => items().any(|(n, cols)| n.eq_ignore_ascii_case(q) && has(cols)),
            None => match scopes.iter().find(|s| s.iter().any(|(_, cols)| has(cols))) {
                Some(level) => level.iter().filter(|(_, cols)| has(cols)).count() == 1,
                None => items().any(|(n, _)| n.eq_ignore_ascii_case(&c.name)),
            },
        };
    });
    ok
}

/// `(e).*` anywhere but as a whole select item, which PostgreSQL 18.6
/// refuses (0A000): in an expression, a call's argument, WHERE or ORDER BY.
/// A row constructor's `t.*` entry, marked alike, is not one.
pub(crate) fn refuse_nested(s: &SelectStatement) -> Result<(), crate::EngineError> {
    let marked = |e: &Expr| {
        let (mut all, mut entries) = (0usize, 0usize);
        crate::describe::walk_expr(e, &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n {
                all += usize::from(name == spg_sql::ast::ROW_STAR);
                if name.eq_ignore_ascii_case("row") {
                    entries += args.iter().filter(|a| spg_sql::ast::is_row_star(a)).count();
                }
            }
        });
        all > entries
    };
    let whole = |e: &Expr| matches!(e, Expr::FunctionCall { name, args, .. } if name == "__record_expand" && !args.iter().any(marked));
    let items = s.items.iter().filter_map(|i| match i {
        spg_sql::ast::SelectItem::Expr { expr, .. } if !whole(expr) => Some(expr),
        _ => None,
    });
    let clauses = s
        .where_
        .iter()
        .chain(&s.having)
        .chain(s.order_by.iter().map(|o| &o.expr));
    if items.chain(clauses).any(marked) {
        return Err(crate::EngineError::Eval(nested_refusal()));
    }
    Ok(())
}

/// PostgreSQL's refusal of `(e).*` anywhere but as a whole select item.
pub(crate) fn nested_refusal() -> crate::eval::EvalError {
    crate::eval::EvalError::Raised {
        sqlstate: "0A000".into(),
        message: String::from("row expansion via \"*\" is not supported here"),
    }
}
