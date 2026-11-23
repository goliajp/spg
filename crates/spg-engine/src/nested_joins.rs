//! A parenthesised join on the right of an outer join, `x LEFT JOIN (a JOIN
//! b ON p) ON q`, which the parser hands over as a derived table of the
//! inner join. Before the statement runs, that table gets one column per
//! column of `a` and `b`, named as written where no other relation inside
//! has the name and `a.col` where one does, and every `a.col` outside it is
//! pointed at the derived table's column. A `*` over duplicated names is
//! spelled out so each column keeps its own name.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, CteBody, Expr, FromClause, FromSlot, LimitExpr, SelectItem, SelectStatement,
    Statement, TableRef, UpdateFromSources,
};
use spg_storage::Catalog;

mod columns;

pub(crate) use columns::columns_for_star;
use columns::{Column, joined, spell_out_stars};

/// The relation a qualifier named inside a nested join: the derived table
/// now holding it, and its column names there by their own.
type Moved = BTreeMap<String, (String, BTreeMap<String, String>)>;

pub(crate) fn rewrite(cat: &Catalog, stmt: &mut Statement) {
    match stmt {
        Statement::Select(s) => select(cat, s, &Moved::new()),
        Statement::Explain(e) => rewrite(cat, &mut e.inner),
        Statement::Insert(i) => {
            if let Some(src) = &mut i.select_source {
                select(cat, src, &Moved::new());
            }
        }
        Statement::Update(u) => {
            let returning = u.returning.iter_mut().flatten().filter_map(item_expr);
            let exprs = (u.assignments.iter_mut().map(|(_, e)| e))
                .chain(u.where_.as_mut())
                .chain(returning)
                .collect();
            dml(cat, u.from_sources.as_deref_mut(), exprs);
        }
        Statement::Delete(d) => {
            let returning = d.returning.iter_mut().flatten().filter_map(item_expr);
            let exprs = d.where_.as_mut().into_iter().chain(returning).collect();
            dml(cat, d.using.as_deref_mut(), exprs);
        }
        _ => {}
    }
}

fn item_expr(it: &mut SelectItem) -> Option<&mut Expr> {
    match it {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    }
}

/// The join a nested join holds.
pub(crate) fn inner_from(t: &mut TableRef) -> Option<&mut FromClause> {
    (t.lateral_subquery.as_deref_mut().filter(|_| t.nested_join)).and_then(|s| s.from.as_mut())
}

fn alias_of(t: &TableRef) -> &str {
    t.alias.as_deref().unwrap_or(t.name.as_str())
}

/// Give each nested join of `s` its columns, and point what `s` reads of
/// the relations inside at them.
fn select(cat: &Catalog, s: &mut SelectStatement, outer: &Moved) {
    let ctes: Vec<spg_sql::ast::Cte> = s.ctes.clone();
    for cte in &mut s.ctes {
        if let CteBody::Select(body) = &mut cte.body {
            select(cat, body, outer);
        }
    }
    let ctes: Vec<&spg_sql::ast::Cte> = ctes.iter().collect();
    let (moved, nested) = match &mut s.from {
        Some(from) => markers(cat, from, &ctes, outer),
        None => (outer.clone(), BTreeMap::new()),
    };
    if !nested.is_empty() {
        spell_out_stars(s, &nested);
    }
    walk(cat, s, &moved);
}

/// The nested joins of `from` given their columns, and what reads the
/// relations inside them is pointed at.
fn markers(
    cat: &Catalog,
    from: &mut FromClause,
    ctes: &[&spg_sql::ast::Cte],
    outer: &Moved,
) -> (Moved, BTreeMap<String, Vec<Column>>) {
    let mut moved = shadowed(outer, Some(from));
    let mut nested: BTreeMap<String, Vec<Column>> = BTreeMap::new();
    for t in core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
    {
        let Some(body) = t.lateral_subquery.as_deref_mut().filter(|_| t.nested_join) else {
            continue;
        };
        let cols = nest(cat, body, ctes, outer);
        let alias = String::from(alias_of(t));
        for c in cols.iter().filter(|c| !c.relation.is_empty()) {
            let entry = (moved.entry(c.relation.clone()))
                .or_insert_with(|| (alias.clone(), BTreeMap::new()));
            entry.1.insert(c.name.clone(), c.out.clone());
        }
        nested.insert(alias, cols);
    }
    (moved, nested)
}

/// An UPDATE's FROM or a DELETE's USING, and what the statement reads of it.
fn dml(cat: &Catalog, sources: Option<&mut UpdateFromSources>, exprs: Vec<&mut Expr>) {
    let moved = match sources {
        Some(src) => {
            let (moved, _) = markers(cat, &mut src.from, &[], &Moved::new());
            walk_from(cat, &mut src.from, &moved);
            if let Some(w) = &mut src.sub_where {
                expr(cat, w, &moved);
            }
            moved
        }
        None => Moved::new(),
    };
    for e in exprs {
        expr(cat, e, &moved);
    }
}

/// The columns of the nested join whose body is `body`, written into its
/// select list.
fn nest(
    cat: &Catalog,
    body: &mut SelectStatement,
    ctes: &[&spg_sql::ast::Cte],
    outer: &Moved,
) -> Vec<Column> {
    // a nested join inside this one first, so its columns are known
    let mut inner_nested: BTreeMap<String, Vec<Column>> = BTreeMap::new();
    if let Some(from) = &mut body.from {
        for t in
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
        {
            if let Some(sub) = t.lateral_subquery.as_deref_mut().filter(|_| t.nested_join) {
                let cols = nest(cat, sub, ctes, outer);
                inner_nested.insert(String::from(alias_of(t)), cols);
            }
        }
    }
    let Some(from) = &body.from else {
        return Vec::new();
    };
    let mut cols = joined(cat, from, ctes, &inner_nested);
    let mut shown: BTreeMap<String, usize> = BTreeMap::new();
    for c in cols.iter().filter(|c| c.visible) {
        *shown.entry(c.name.clone()).or_default() += 1;
    }
    for c in &mut cols {
        c.out = if c.visible && shown.get(&c.name) == Some(&1) {
            c.name.clone()
        } else {
            alloc::format!("{}.{}", c.relation, c.name)
        };
    }
    let item = |read: &ColumnName, out: &str| SelectItem::Expr {
        expr: Expr::Column(read.clone()),
        alias: Some(String::from(out)),
    };
    body.items = cols.iter().map(|c| item(&c.read, &c.out)).collect();
    // a name two relations show reads as ambiguous, as it does unnested
    for c in cols
        .iter()
        .filter(|c| c.visible && shown.get(&c.name) > Some(&1))
    {
        body.items.push(item(&c.read, &c.name));
    }
    // the body's own ON conditions read the relations inside it as written
    let moved = inner_nested
        .iter()
        .fold(shadowed(outer, None), |mut m, (alias, v)| {
            for c in v.iter().filter(|c| !c.relation.is_empty()) {
                let e = m
                    .entry(c.relation.clone())
                    .or_insert_with(|| (alias.clone(), BTreeMap::new()));
                e.1.insert(c.name.clone(), c.out.clone());
            }
            m
        });
    if let Some(from) = &mut body.from {
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                expr(cat, on, &moved);
            }
        }
    }
    cols
}

/// `outer` less what the FROM items of `from` name again.
fn shadowed(outer: &Moved, from: Option<&FromClause>) -> Moved {
    let mut m = outer.clone();
    if let Some(f) = from {
        for t in core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)) {
            m.remove(alias_of(t));
        }
    }
    m
}

fn expr(cat: &Catalog, e: &mut Expr, moved: &Moved) {
    let _: Result<(), ()> = e.for_each_node_mut(
        &mut |n| {
            if let Expr::Column(c) = n
                && let Some(q) = &c.qualifier
                && let Some((alias, cols)) = moved.get(q)
                && let Some(out) = cols.get(&c.name)
            {
                c.qualifier = Some(alias.clone());
                c.name = out.clone();
            }
            Ok(())
        },
        &mut |sub| {
            select(cat, sub, moved);
            Ok(())
        },
    );
}

/// Every expression of `s` and the queries nested in it, read against `moved`.
fn walk(cat: &Catalog, s: &mut SelectStatement, moved: &Moved) {
    if let Some(from) = &mut s.from {
        walk_from(cat, from, moved);
    }
    walk_rest(cat, s, moved);
}

/// The expressions and queries the FROM items of `from` carry, and its ONs.
fn walk_from(cat: &Catalog, from: &mut FromClause, moved: &Moved) {
    {
        let mut slots = |t: &mut TableRef| {
            let _: Result<(), ()> = t.try_for_each_slot_mut(&mut |slot| {
                match slot {
                    FromSlot::Expr(e) => expr(cat, e, moved),
                    FromSlot::Select(sub) => select(cat, sub, moved),
                }
                Ok(())
            });
        };
        slots(&mut from.primary);
        for j in &mut from.joins {
            // a nested join's body was written by `nest`
            if !j.table.nested_join {
                slots(&mut j.table);
            }
            if let Some(on) = &mut j.on {
                expr(cat, on, moved);
            }
        }
    }
}

fn walk_rest(cat: &Catalog, s: &mut SelectStatement, moved: &Moved) {
    for e in s.distinct_on.iter_mut().chain(&mut s.window_check_exprs) {
        expr(cat, e, moved);
    }
    for it in &mut s.items {
        if let SelectItem::Expr { expr: e, .. } = it {
            expr(cat, e, moved);
        }
    }
    for e in s.where_.iter_mut().chain(&mut s.having) {
        expr(cat, e, moved);
    }
    for e in s.group_by.iter_mut().flatten() {
        expr(cat, e, moved);
    }
    for o in &mut s.order_by {
        expr(cat, &mut o.expr, moved);
    }
    for l in s.limit.iter_mut().chain(&mut s.offset) {
        if let LimitExpr::Expr(e) = l {
            expr(cat, e, moved);
        }
    }
    for (_, peer) in &mut s.unions {
        select(cat, peer, moved);
    }
}
