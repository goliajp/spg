//! A correlated subquery whose own SELECT locks.
//!
//! PostgreSQL 18.6 runs it once per row it is evaluated for and locks the
//! rows each run returns. Where it sits decides those rows: in the select
//! list, the rows the query emits (`… ORDER BY k LIMIT 1` evaluates it
//! once); in WHERE or a join's ON, the rows that pass the other conditions;
//! in HAVING, every group; in ORDER BY, every row sorted; in UPDATE or
//! DELETE, the target rows. SPG asks the same question: each such
//! subquery, reduced to the identities of the rows it returns, is
//! collected with `ARRAY(…)` over the rows it would run for, and those
//! rows are locked.

mod dml;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, SelectItem, SelectStatement};

use super::relations::{Exposed, parse_select};
use crate::{Engine, EngineError};

impl Engine {
    /// The correlated locking subqueries of `sel`, its CTEs, UNION arms and
    /// derived tables; their clauses are cleared once their rows are locked.
    pub(super) fn lock_correlated(&mut self, sel: &mut SelectStatement) -> Result<(), EngineError> {
        for cte in &mut sel.ctes {
            if let CteBody::Select(body) = &mut cte.body {
                self.lock_correlated(body)?;
            }
        }
        for (_, arm) in &mut sel.unions {
            self.lock_correlated(arm)?;
        }
        self.lock_correlated_in_derived(sel)?;
        let ctes: Vec<String> = sel.ctes.iter().map(|c| c.name.clone()).collect();
        let mut in_items = Vec::new();
        for item in &mut sel.items {
            if let SelectItem::Expr { expr, .. } = item {
                in_items.extend(take_locking_correlated(expr));
            }
        }
        let (in_where, where_others) = split_where(sel.where_.as_mut());
        let (in_having, having_others) = split_where(sel.having.as_mut());
        let mut in_order = Vec::new();
        for o in &mut sel.order_by {
            in_order.extend(take_locking_correlated(&mut o.expr));
        }
        let mut in_on = Vec::new();
        if let Some(f) = sel.from.as_mut() {
            for (i, j) in f.joins.iter_mut().enumerate() {
                let (subs, others) = split_where(j.on.as_mut());
                if !subs.is_empty() {
                    in_on.push((i, subs, others));
                }
            }
        }
        let mut base = sel.clone();
        base.locking = None;
        base.unions.clear();

        self.lock_runs(in_items, &base, &ctes)?;

        let mut rows = before_grouping(&base);
        rows.where_ = where_others;
        self.lock_runs(in_where, &rows, &ctes)?;

        let mut groups = base.clone();
        groups.having = having_others;
        clear_ordering(&mut groups);
        self.lock_runs(in_having, &groups, &ctes)?;

        let mut sorted = base.clone();
        clear_ordering(&mut sorted);
        self.lock_runs(in_order, &sorted, &ctes)?;

        for (i, subs, others) in in_on {
            let mut pairs = before_grouping(&base);
            if let Some(f) = pairs.from.as_mut() {
                f.joins[i].on = Some(match others {
                    Some(o) => o,
                    None => {
                        spg_sql::parser::parse_expression("true").map_err(EngineError::Parse)?
                    }
                });
            }
            self.lock_runs(subs, &pairs, &ctes)?;
        }
        Ok(())
    }

    /// Locks, for each subquery in `subs`, the rows it returns for each row
    /// `rows` produces. `rows`' select list is replaced.
    pub(super) fn lock_runs(
        &mut self,
        subs: Vec<SelectStatement>,
        rows: &SelectStatement,
        ctes: &[String],
    ) -> Result<(), EngineError> {
        for sub in subs {
            let Some(lock) = sub.locking.as_deref().cloned() else {
                continue;
            };
            self.validate_locking_clause(&sub)?;
            let mut body = sub;
            body.locking = None;
            let mut exposed = Exposed::default();
            let ids = self.expose_rows(&mut body, &lock.of_tables, &lock, ctes, &mut exposed)?;
            if ids.is_empty() {
                continue;
            }
            pin_order_by(&mut body);
            let mut probe = rows.clone();
            // Only the identities: the select list may call nextval() or
            // anything else that must run once.
            probe.items = Vec::with_capacity(ids.len());
            for id in ids {
                let mut one = body.clone();
                one.items = alloc::vec![SelectItem::Expr {
                    expr: spg_sql::parser::parse_expression(&alloc::format!("({id})::text"))
                        .map_err(EngineError::Parse)?,
                    alias: None,
                }];
                probe.items.push(SelectItem::Expr {
                    expr: spg_sql::parser::parse_expression(&alloc::format!("ARRAY({one})"))
                        .map_err(EngineError::Parse)?,
                    alias: None,
                });
            }
            self.lock_probe_rows(&probe, &exposed.keys, &lock)?;
        }
        Ok(())
    }

    /// A derived table whose body holds a correlated locking subquery runs
    /// it for the rows the enclosing query keeps: the enclosing WHERE's
    /// conditions on that table are pushed in, as PostgreSQL does.
    fn lock_correlated_in_derived(&mut self, sel: &mut SelectStatement) -> Result<(), EngineError> {
        let Some(from) = sel.from.as_ref() else {
            return Ok(());
        };
        let alone = from.joins.is_empty();
        let mut pushed: Vec<Option<Expr>> = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let name = super::relations::shown(t);
            pushed.push(t.lateral_subquery.as_deref().and_then(|inner| {
                let on_it = super::nested::conditions_for(sel, &name, alone)?;
                inside(inner, &on_it, &name)
            }));
        }
        let Some(from) = sel.from.as_mut() else {
            return Ok(());
        };
        let refs =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for (t, push) in refs.zip(pushed) {
            let Some(inner) = t.lateral_subquery.as_deref_mut() else {
                continue;
            };
            if crate::subquery::select_is_correlated(inner) {
                continue;
            }
            let mut asked = inner.clone();
            if let Some(p) = push {
                asked.where_ = Some(match asked.where_.take() {
                    Some(w) => super::nested::and(w, p),
                    None => p,
                });
            }
            self.lock_correlated(&mut asked)?;
            clear_locking_correlated(inner);
        }
        Ok(())
    }
}

/// `cond`, written over the derived table `name`, in terms of `inner`'s
/// own FROM — `None` when a column does not map to one of its outputs or
/// PostgreSQL would not push into it.
fn inside(inner: &SelectStatement, cond: &Expr, name: &str) -> Option<Expr> {
    if inner.limit.is_some()
        || inner.offset.is_some()
        || inner.distinct
        || !inner.distinct_on.is_empty()
        || inner.group_by.is_some()
        || !inner.unions.is_empty()
    {
        return None;
    }
    let mut out = cond.clone();
    let ok = core::cell::Cell::new(true);
    let _ = out.for_each_node_mut::<()>(
        &mut |n| {
            let Expr::Column(c) = n else {
                return Ok(());
            };
            if !c
                .qualifier
                .as_deref()
                .is_none_or(|q| q.eq_ignore_ascii_case(name))
            {
                return Ok(());
            }
            let named = inner.items.iter().find_map(|i| match i {
                SelectItem::Expr { expr, alias } => {
                    let out = alias
                        .clone()
                        .unwrap_or_else(|| crate::select::default_output_name(expr, false));
                    (out == c.name).then(|| expr.clone())
                }
                _ => None,
            });
            match named {
                Some(e) => *n = e,
                None if inner
                    .items
                    .iter()
                    .any(|i| matches!(i, SelectItem::Wildcard)) =>
                {
                    c.qualifier = None;
                }
                None => ok.set(false),
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    ok.get().then_some(out)
}

/// The conjuncts of `w` that hold a correlated locking subquery (taken
/// out, their clauses cleared in `w`), and the rest.
pub(super) fn split_where(w: Option<&mut Expr>) -> (Vec<SelectStatement>, Option<Expr>) {
    let Some(w) = w else {
        return (Vec::new(), None);
    };
    let mut subs = Vec::new();
    let mut others: Option<Expr> = None;
    for c in crate::reorder::split_and_conjunctions(&w.clone()) {
        let mut c = c.clone();
        let found = take_locking_correlated(&mut c);
        if found.is_empty() {
            others = Some(match others {
                None => c,
                Some(o) => super::nested::and(o, c),
            });
        }
        subs.extend(found);
    }
    take_locking_correlated(w);
    (subs, others)
}

/// The locking correlated subqueries directly in `e` (not inside another
/// subquery), each taken out of `e` with its clause cleared there.
pub(super) fn take_locking_correlated(e: &mut Expr) -> Vec<SelectStatement> {
    let mut found = Vec::new();
    let _ = e.for_each_node_mut::<()>(
        &mut |node| {
            let s = match node {
                Expr::ScalarSubquery(s)
                | Expr::Exists { subquery: s, .. }
                | Expr::InSubquery { subquery: s, .. }
                | Expr::RowInSubquery { subquery: s, .. }
                | Expr::RowCmpSubquery { subquery: s, .. } => s,
                _ => return Ok(()),
            };
            if s.locking.is_some() && crate::subquery::select_is_correlated(s) {
                found.push((**s).clone());
                s.locking = None;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

fn clear_locking_correlated(sel: &mut SelectStatement) {
    let _ = crate::substitute::walk_select_exprs_mut(sel, &mut |e| {
        take_locking_correlated(e);
        Ok(())
    });
    for (_, arm) in &mut sel.unions {
        clear_locking_correlated(arm);
    }
}

/// The rows of `sel` before GROUP BY, DISTINCT, ORDER BY and LIMIT.
fn before_grouping(sel: &SelectStatement) -> SelectStatement {
    let mut rows = sel.clone();
    rows.group_by = None;
    rows.group_by_all = false;
    rows.having = None;
    rows.distinct = false;
    rows.distinct_on.clear();
    clear_ordering(&mut rows);
    rows
}

fn clear_ordering(sel: &mut SelectStatement) {
    sel.order_by.clear();
    sel.limit = None;
    sel.offset = None;
    sel.limit_with_ties = false;
}

/// ORDER BY items that name an output column by position or alias, spelled
/// out, so the select list can be replaced.
fn pin_order_by(sel: &mut SelectStatement) {
    for o in &mut sel.order_by {
        let item = match &o.expr {
            Expr::Literal(spg_sql::ast::Literal::Integer(n)) => usize::try_from(*n)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| sel.items.get(i)),
            Expr::Column(c) if c.qualifier.is_none() => sel
                .items
                .iter()
                .find(|i| matches!(i, SelectItem::Expr { alias: Some(a), .. } if *a == c.name)),
            _ => None,
        };
        if let Some(SelectItem::Expr { expr, .. }) = item {
            o.expr = expr.clone();
        }
    }
}

/// `SELECT 1 FROM table [AS alias]`, the rows an UPDATE or DELETE targets.
fn select_from(
    table: &str,
    qualified: bool,
    alias: Option<&str>,
) -> Result<SelectStatement, EngineError> {
    let alias = alias.map_or_else(String::new, |a| {
        alloc::format!(" AS \"{}\"", a.replace('"', "\"\""))
    });
    parse_select(&alloc::format!(
        "SELECT 1 FROM {}{alias}",
        spg_sql::namespace::written_sql(table, qualified)
    ))
}
