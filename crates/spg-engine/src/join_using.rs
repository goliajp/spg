//! v7.37.16 — `JOIN … USING (cols)` column-merge + `NATURAL JOIN`.
//!
//! PostgreSQL merges the join columns of a `USING` / `NATURAL` join into a
//! single unqualified output column:
//!   * INNER / LEFT   → the value comes from the LEFT input (`t1.c`)
//!   * RIGHT          → from the RIGHT input (`t2.c`)
//!   * FULL           → `COALESCE(t1.c, t2.c)`
//! The merged column is unqualified `c`, resolves unambiguously (a bare
//! `SELECT c` is legal), and comes first among the join's columns in
//! `SELECT *`. The two physical columns `t1.c` / `t2.c` stay individually
//! addressable through their qualifier.
//!
//! Rather than teach the generic column resolver / projection about
//! merged columns (which would touch every eval + projection site), this
//! pass runs ONCE at the top of the SELECT executor and rewrites the
//! statement into an equivalent one the existing executor already
//! handles:
//!   * unqualified references to a merged column (in the SELECT list,
//!     WHERE, GROUP BY, HAVING, ORDER BY) become the concrete pick
//!     expression (`t1.c` / `t2.c` / `COALESCE(...)`);
//!   * `SELECT *` expands to each join's columns in PostgreSQL's order, all
//!     as explicit items with bare output names;
//!   * `NATURAL` joins have their common columns resolved from the table
//!     schemas, an equivalent `ON` predicate synthesised, and the merge
//!     applied exactly like an explicit `USING`.
//!
//! A join binds tighter than a comma: `v, w JOIN y USING (id)` merges
//! `w.id` and `y.id` only, and `v.id` stays a column of its own, so a bare
//! `id` there is ambiguous, as on PostgreSQL 18.6.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, ColumnName, Expr, JoinKind, Literal, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

mod columns;

/// An output column of a FROM item or join: what reads it, its name, and
/// whether it is a merged one.
type Out = (Expr, String, bool);

impl Engine {
    /// Resolve `NATURAL` / `USING` joins in `stmt`'s FROM clause into an
    /// equivalent statement with the column-merge applied. Returns
    /// `Ok(None)` when no join needs it (the fast path — no allocation),
    /// or a fully-rewritten owned statement the regular executor runs.
    pub(crate) fn desugar_using_natural(
        &self,
        stmt: &SelectStatement,
    ) -> Result<Option<SelectStatement>, EngineError> {
        let Some(from) = &stmt.from else {
            return Ok(None);
        };
        if !merges(from) {
            return Ok(None);
        }
        // [primary, peer0, peer1, …]: the qualifier and the columns, `None`
        // for a source whose schema is not resolvable here
        let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        let sources: Vec<(String, Option<Vec<String>>)> =
            tables.map(|t| self.table_qual_and_columns(t)).collect();
        let outs = |i: usize| -> Option<Vec<Out>> {
            let (q, cols) = &sources[i];
            let cols = cols.as_ref()?;
            Some(
                cols.iter()
                    .map(|c| (col_ref(q, c), c.clone(), false))
                    .collect(),
            )
        };
        // each comma-separated FROM item's columns; a join folds into the
        // item it continues
        let mut items: Vec<Option<Vec<Out>>> = alloc::vec![outs(0)];
        let mut segment_qual = sources[0].0.clone();
        let mut all_merged: Vec<Out> = Vec::new();
        let mut new_from = from.clone();
        for (i, join) in new_from.joins.iter_mut().enumerate() {
            let (peer, right) = (&sources[i + 1].0, outs(i + 1));
            if join.comma {
                items.push(right);
                segment_qual.clone_from(peer);
                continue;
            }
            let left = items.last_mut().expect("seeded");
            let shared: Vec<String> = match (&join.using_cols, join.natural) {
                (Some(u), _) => u.clone(),
                (None, true) => {
                    let (Some(l), Some(r)) = (left.as_ref(), right.as_ref()) else {
                        return Err(EngineError::Unsupported(
                            "NATURAL JOIN requires both inputs to be tables with a known schema"
                                .to_string(),
                        ));
                    };
                    let common = l.iter().filter(|o| r.iter().any(|p| p.1 == o.1));
                    common.map(|o| o.1.clone()).collect()
                }
                (None, false) => Vec::new(),
            };
            let is_merge = join.natural || join.using_cols.is_some();
            // the left side's column of a name: its merged or own one
            let left_of = |c: &String| {
                let found = left.as_ref().and_then(|l| l.iter().find(|o| o.1 == *c));
                found.map_or_else(|| col_ref(&segment_qual, c), |o| o.0.clone())
            };
            let mut on_acc: Option<Expr> = None;
            let mut merged: Vec<Out> = Vec::new();
            for c in &shared {
                let (l, r) = (left_of(c), col_ref(peer, c));
                let eq = binary(l.clone(), BinOp::Eq, r.clone());
                on_acc = Some(match on_acc {
                    None => eq,
                    Some(acc) => binary(acc, BinOp::And, eq),
                });
                let pick = match join.kind {
                    JoinKind::Right => r,
                    JoinKind::FullOuter => Expr::FunctionCall {
                        syntax: spg_sql::ast::CallSyntax::Written,
                        name: "coalesce".to_string(),
                        args: alloc::vec![l, r],
                    },
                    _ => l,
                };
                merged.push((pick, c.clone(), true));
            }
            // a NATURAL join's ON is built here; an explicit USING already
            // carries an equivalent one from the parser
            if join.natural {
                match on_acc {
                    None if join.kind == JoinKind::Inner => {
                        join.kind = JoinKind::Cross;
                        join.on = None;
                    }
                    None => join.on = Some(Expr::Literal(Literal::Bool(true))),
                    on => join.on = on,
                }
            }
            join.natural = false;
            join.using_cols = None;
            all_merged.extend(merged.iter().cloned());
            *left = match (left.take(), right) {
                (Some(l), Some(r)) if is_merge => {
                    let rest = |o: &Out| !shared.contains(&o.1);
                    let l = l.into_iter().filter(rest);
                    Some(
                        merged
                            .into_iter()
                            .chain(l)
                            .chain(r.into_iter().filter(rest))
                            .collect(),
                    )
                }
                (Some(mut l), Some(r)) => {
                    l.extend(r);
                    Some(l)
                }
                _ => None,
            };
        }
        let star: Option<Vec<Out>> = items
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(|v| v.concat());

        let mut new_stmt = stmt.clone();
        new_stmt.from = Some(new_from);
        let wildcard = new_stmt
            .items
            .iter()
            .any(|i| matches!(i, SelectItem::Wildcard));
        if star.is_none() && wildcard {
            return Err(EngineError::Unsupported(
                "SELECT * over a USING/NATURAL join requires table sources with known schemas"
                    .to_string(),
            ));
        }
        // without every source's columns, only the merged ones are known
        let star = star.unwrap_or(all_merged);
        if !star.iter().any(|o| o.2) {
            return Ok(Some(new_stmt));
        }
        // a bare name reads its merged column when it is the only column of
        // that name; one another FROM item also has is left to the column
        // check, which refuses it as ambiguous
        let mut rewrite = |e: &mut Expr| {
            crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
                let Expr::Column(c) = n else {
                    return false;
                };
                let mut named = star.iter().filter(|o| o.1 == c.name);
                match (c.qualifier.is_none(), named.next(), named.next()) {
                    (true, Some(o), None) if o.2 => *n = o.0.clone(),
                    _ => return false,
                }
                true
            });
        };
        for item in &mut new_stmt.items {
            if let SelectItem::Expr { expr, .. } = item {
                rewrite(expr);
            }
        }
        let clauses = new_stmt.where_.iter_mut().chain(new_stmt.having.iter_mut());
        clauses
            .chain(new_stmt.group_by.iter_mut().flatten())
            .chain(new_stmt.order_by.iter_mut().map(|o| &mut o.expr))
            .chain(new_stmt.distinct_on.iter_mut())
            .for_each(&mut rewrite);
        // the first `*` is the merged shape; a second adds nothing here. A
        // `t.*` is that item's own columns, its merged ones included
        let mut spliced = false;
        let own = |q: &str| -> Option<Vec<Out>> {
            let (_, cols) = sources.iter().find(|(n, _)| n.eq_ignore_ascii_case(q))?;
            Some(
                cols.as_ref()?
                    .iter()
                    .map(|c| (col_ref(q, c), c.clone(), false))
                    .collect(),
            )
        };
        new_stmt.items = core::mem::take(&mut new_stmt.items)
            .into_iter()
            .flat_map(|it| match it {
                SelectItem::Wildcard if spliced => Vec::new(),
                SelectItem::Wildcard => {
                    spliced = true;
                    as_items(&star)
                }
                SelectItem::QualifiedWildcard(q) => match own(&q) {
                    Some(cols) => as_items(&cols),
                    None => alloc::vec![SelectItem::QualifiedWildcard(q)],
                },
                other => alloc::vec![other],
            })
            .collect();
        let explicit = new_stmt
            .items
            .iter()
            .all(|i| matches!(i, SelectItem::Expr { .. }));
        // a position counts the columns `*` became, which the statement's
        // preparation could not
        for o in new_stmt
            .order_by
            .iter_mut()
            .filter(|o| explicit && o.collation.is_none())
        {
            let Expr::Literal(Literal::Integer(n)) = o.expr else {
                continue;
            };
            let at = usize::try_from(n).ok().and_then(|n| n.checked_sub(1));
            if let Some(SelectItem::Expr { expr, .. }) = at.and_then(|i| new_stmt.items.get(i))
                && !matches!(expr, Expr::Literal(Literal::Integer(_)))
            {
                o.expr = expr.clone();
            }
        }
        Ok(Some(new_stmt))
    }
}

fn as_items(outs: &[Out]) -> Vec<SelectItem> {
    (outs.iter())
        .map(|o| SelectItem::Expr {
            expr: o.0.clone(),
            alias: Some(o.1.clone()),
        })
        .collect()
}

/// Whether a join in `from` merges its columns by USING or NATURAL.
pub(crate) fn merges(from: &spg_sql::ast::FromClause) -> bool {
    from.joins
        .iter()
        .any(|j| j.natural || j.using_cols.is_some())
}

/// Build a qualified column reference `qual.name`.
fn col_ref(qual: &str, name: &str) -> Expr {
    Expr::Column(ColumnName {
        token: spg_sql::ast::SrcToken::NONE,
        qualifier: Some(qual.to_string()),
        name: name.to_string(),
    })
}

fn binary(lhs: Expr, op: BinOp, rhs: Expr) -> Expr {
    Expr::Binary {
        lhs: alloc::boxed::Box::new(lhs),
        op,
        rhs: alloc::boxed::Box::new(rhs),
    }
}
