//! Locking clauses inside a statement's subqueries.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, ColumnName, Expr, SelectStatement};

use super::relations::{Exposed, nullable_sides, parse_select, shown};
use crate::{Engine, EngineError};

impl crate::Engine {
    /// 9.2.0 — the locking clauses inside a statement's subqueries.
    ///
    /// They were parsed and ignored without a word: measured, one
    /// transaction's `SELECT * FROM (SELECT id FROM t WHERE id = 1 FOR
    /// UPDATE) s` left another's `FOR UPDATE NOWAIT` on the row free to
    /// take it (PostgreSQL 18: 55P03), and the queue shape `UPDATE jobs …
    /// WHERE id = (SELECT id … FOR UPDATE SKIP LOCKED)` waited for the
    /// first worker's row where PostgreSQL skips to the next one.
    ///
    /// An uncorrelated subquery in an expression whose own SELECT locks
    /// is run here, under `&mut self`: the pre-pass locks its rows (and
    /// notes those another transaction holds), the subquery is evaluated
    /// with those excluded, and its value replaces it, so the statement
    /// runs on as before. A derived table or a CTE whose body locks has
    /// its rows locked here and keeps its skip set for the statement, and a
    /// correlated one is run for the rows its position evaluates it on,
    /// through however many subqueries enclose it. Whatever is still left
    /// is told to the client.
    pub(crate) fn lock_nested_subqueries(
        &mut self,
        stmt: &mut spg_sql::ast::Statement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::Statement as S;
        if super::nested_locking_strength(stmt).is_none() {
            return Ok(());
        }
        let mut on_expr = |e: &mut spg_sql::ast::Expr| -> Result<(), crate::EngineError> {
            self.lock_expr_subqueries(e, cancel)
        };
        match stmt {
            S::Select(sel) => self.lock_inside_select(sel, cancel)?,
            S::Insert(i) => {
                crate::substitute::walk_insert_exprs_mut(i, &mut on_expr)?;
                if let Some(src) = i.select_source.as_deref_mut() {
                    self.lock_correlated(src)?;
                }
            }
            S::Update(u) => {
                crate::substitute::walk_update_exprs_mut(u, &mut on_expr)?;
                self.lock_correlated_update(u)?;
            }
            S::Delete(d) => {
                crate::substitute::walk_delete_exprs_mut(d, &mut on_expr)?;
                self.lock_correlated_delete(d)?;
            }
            S::Merge(m) => {
                crate::substitute::walk_merge_exprs_mut(m, &mut on_expr)?;
                self.lock_merge(m)?;
            }
            _ => {}
        }
        if let Some(strength) = super::nested_locking_strength(stmt) {
            self.notice(alloc::format!(
                "{} inside this subquery is accepted but NOT enforced by SPG yet; \
                 rows are returned unlocked",
                super::lock_verb(strength)
            ));
        }
        Ok(())
    }

    /// Every locking clause a SELECT reads under — in its expressions, its
    /// correlated subqueries, its derived tables and CTEs.
    fn lock_inside_select(
        &mut self,
        sel: &mut SelectStatement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), EngineError> {
        self.validate_locking_clause(sel)?;
        crate::substitute::walk_select_exprs_mut(sel, &mut |e| {
            self.lock_expr_subqueries(e, cancel)
        })?;
        self.lock_correlated(sel)?;
        self.lock_locking_derived(sel)?;
        self.lock_cte_bodies(sel)
    }

    fn lock_expr_subqueries(
        &mut self,
        e: &mut spg_sql::ast::Expr,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::Expr;
        e.for_each_node_mut::<crate::EngineError>(
            &mut |node| {
                let inner = match node {
                    Expr::ScalarSubquery(s)
                    | Expr::Exists { subquery: s, .. }
                    | Expr::InSubquery { subquery: s, .. }
                    | Expr::RowInSubquery { subquery: s, .. }
                    | Expr::RowCmpSubquery { subquery: s, .. } => &mut **s,
                    _ => return Ok(()),
                };
                if crate::subquery::select_is_correlated(inner) {
                    return Ok(());
                }
                if inner.locking.is_none() {
                    // Run once for the statement: what it holds locks as it
                    // would standing alone.
                    if super::find::deep_lock(inner).is_some() {
                        self.lock_inside_select(inner, cancel)?;
                    }
                    return Ok(());
                }
                let inner = inner.clone();
                self.lock_skip_rows.clear();
                self.run_locking_prepass(&inner)?;
                let value = self.subquery_replacement(node, cancel);
                self.lock_skip_rows.clear();
                if let Some(v) = value? {
                    *node = v;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        )
    }
}

impl Engine {
    /// The derived tables in `sel`'s FROM whose own SELECT locks, at any
    /// depth. PostgreSQL 18.6 locks every row such a table returns, after
    /// the enclosing WHERE's conditions on it alone are pushed into it
    /// (`SELECT * FROM (SELECT * FROM t FOR UPDATE) s WHERE id = 1` locks
    /// one row; the same with `ORDER BY id LIMIT 1` outside locks all of
    /// them). Conditions the planner might derive from a join are not
    /// pushed, so SPG can hold more rows than PG there, never fewer.
    pub(crate) fn lock_locking_derived(
        &mut self,
        sel: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        let Some(from) = sel.from.as_ref() else {
            return Ok(());
        };
        let nullable = nullable_sides(from);
        let alone = from.joins.is_empty();
        let count = 1 + from.joins.len();
        for i in 0..count {
            let Some(from) = sel.from.as_mut() else {
                return Ok(());
            };
            let t = if i == 0 {
                &mut from.primary
            } else {
                &mut from.joins[i - 1].table
            };
            let Some(inner) = t.lateral_subquery.as_deref_mut() else {
                continue;
            };
            if crate::subquery::select_is_correlated(inner) {
                continue;
            }
            let Some(lock) = inner.locking.as_deref().cloned() else {
                self.lock_locking_derived(inner)?;
                continue;
            };
            self.validate_locking_clause(inner)?;
            let name = shown(t);
            let mut entry = t.clone();
            if let Some(body) = entry.lateral_subquery.as_deref_mut() {
                body.locking = None;
            }
            let mut probe = parse_select("SELECT 1 FROM (SELECT 1) s")?;
            let merged = entry
                .lateral_subquery
                .as_deref()
                .is_some_and(|b| b.limit.is_none() && b.offset.is_none());
            if merged && !nullable.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                probe.where_ = conditions_for(sel, &name, alone);
            }
            let mut exposed = Exposed::default();
            let ctes: Vec<_> = sel.ctes.iter().map(|c| c.name.clone()).collect();
            let ids = self.expose_derived(
                &mut entry,
                &name,
                &lock.of_tables,
                &lock,
                &ctes,
                &mut exposed,
            )?;
            if !ids.is_empty() {
                probe.ctes = sel.ctes.clone();
                if let Some(f) = probe.from.as_mut() {
                    f.primary = entry;
                }
                probe.items = ids
                    .into_iter()
                    .map(|expr| spg_sql::ast::SelectItem::Expr { expr, alias: None })
                    .collect();
                self.lock_probe_rows(&probe, &exposed.keys, &lock)?;
            }
            if let Some(from) = sel.from.as_mut() {
                let t = if i == 0 {
                    &mut from.primary
                } else {
                    &mut from.joins[i - 1].table
                };
                if let Some(inner) = t.lateral_subquery.as_deref_mut() {
                    inner.locking = None;
                }
            }
        }
        Ok(())
    }

    /// A CTE whose body locks: the body's rows are locked before the
    /// statement runs (and those another transaction holds left out of it
    /// under SKIP LOCKED), and the body then reads as a plain query.
    fn lock_cte_bodies(&mut self, sel: &mut SelectStatement) -> Result<(), EngineError> {
        for cte in &mut sel.ctes {
            let spg_sql::ast::CteBody::Select(body) = &mut cte.body else {
                continue;
            };
            if crate::subquery::select_is_correlated(body) {
                continue;
            }
            if body.locking.is_some() {
                self.run_locking_prepass(body)?;
                body.locking = None;
            } else {
                self.lock_locking_derived(body)?;
            }
        }
        Ok(())
    }
}

/// The conditions of `sel` PostgreSQL pushes into its FROM item `name`.
pub(super) fn conditions_for(sel: &SelectStatement, name: &str, alone: bool) -> Option<Expr> {
    let own = sel
        .where_
        .as_ref()
        .and_then(|w| conditions_on(w, name, alone));
    constants_for(sel, name).into_iter().chain(own).reduce(and)
}

/// The conjuncts of `w` that read only the relation called `name` (or, when
/// it is alone in FROM, only unqualified columns) and call no function or
/// subquery — those PostgreSQL pushes into a derived table.
fn conditions_on(w: &Expr, name: &str, alone: bool) -> Option<Expr> {
    let mut kept: Option<Expr> = None;
    for c in crate::reorder::split_and_conjunctions(w) {
        let ok = core::cell::Cell::new(true);
        let mut probe = c.clone();
        let _ = probe.for_each_node_mut::<()>(
            &mut |n| {
                match n {
                    Expr::Column(col) => {
                        let mine = col
                            .qualifier
                            .as_deref()
                            .map_or(alone, |q| q.eq_ignore_ascii_case(name));
                        if !mine {
                            ok.set(false);
                        }
                    }
                    Expr::FunctionCall { .. } | Expr::WindowFunction { .. } => ok.set(false),
                    _ => {}
                }
                Ok(())
            },
            &mut |_| {
                ok.set(false);
                Ok(())
            },
        );
        if ok.get() {
            kept = Some(match kept {
                None => c.clone(),
                Some(k) => and(k, c.clone()),
            });
        }
    }
    kept
}

/// `name.col = constant` for each column of `name` that the WHERE clause or
/// an inner join's ON ties, through `=` between qualified columns, to a
/// column it sets equal to a constant — the conditions PostgreSQL derives
/// from `lk.id = 1 AND s.k = lk.id` and pushes into `s`.
fn constants_for(sel: &SelectStatement, name: &str) -> Vec<Expr> {
    use spg_sql::ast::JoinKind as K;
    let mut conjuncts: Vec<&Expr> = Vec::new();
    if let Some(w) = &sel.where_ {
        conjuncts.extend(crate::reorder::split_and_conjunctions(w));
    }
    if let Some(from) = &sel.from {
        for j in &from.joins {
            if matches!(j.kind, K::Inner | K::Cross)
                && let Some(on) = &j.on
            {
                conjuncts.extend(crate::reorder::split_and_conjunctions(on));
            }
        }
    }
    let column = |e: &Expr| match e {
        Expr::Column(c) if c.qualifier.is_some() => Some(c.clone()),
        _ => None,
    };
    let same = |a: &ColumnName, b: &ColumnName| {
        a.name == b.name
            && a.qualifier.as_deref().map(str::to_ascii_lowercase)
                == b.qualifier.as_deref().map(str::to_ascii_lowercase)
    };
    let mut known: Vec<(ColumnName, Expr)> = Vec::new();
    let mut pairs: Vec<(ColumnName, ColumnName)> = Vec::new();
    for c in conjuncts {
        let Expr::Binary {
            op: BinOp::Eq,
            lhs,
            rhs,
        } = c
        else {
            continue;
        };
        match (column(lhs), column(rhs)) {
            (Some(a), Some(b)) => pairs.push((a, b)),
            (Some(a), None) if matches!(**rhs, Expr::Literal(_)) => {
                known.push((a, (**rhs).clone()))
            }
            (None, Some(b)) if matches!(**lhs, Expr::Literal(_)) => {
                known.push((b, (**lhs).clone()))
            }
            _ => {}
        }
    }
    loop {
        let before = known.len();
        for (a, b) in &pairs {
            for (x, y) in [(a, b), (b, a)] {
                if !known.iter().any(|(k, _)| same(k, y))
                    && let Some(v) = known
                        .iter()
                        .find(|(k, _)| same(k, x))
                        .map(|(_, v)| v.clone())
                {
                    known.push((y.clone(), v));
                }
            }
        }
        if known.len() == before {
            break;
        }
    }
    known
        .into_iter()
        .filter(|(c, _)| {
            c.qualifier
                .as_deref()
                .is_some_and(|q| q.eq_ignore_ascii_case(name))
        })
        .map(|(c, v)| Expr::Binary {
            op: BinOp::Eq,
            lhs: alloc::boxed::Box::new(Expr::Column(c)),
            rhs: alloc::boxed::Box::new(v),
        })
        .collect()
}

pub(super) fn and(a: Expr, b: Expr) -> Expr {
    Expr::Binary {
        op: BinOp::And,
        lhs: alloc::boxed::Box::new(a),
        rhs: alloc::boxed::Box::new(b),
    }
}
