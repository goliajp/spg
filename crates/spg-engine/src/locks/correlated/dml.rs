//! UPDATE and DELETE: a correlated locking subquery runs for the target
//! rows — in WHERE, those that pass the other conditions; in SET or
//! RETURNING, those the statement changes.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, DeleteStatement, Expr, FromJoin, JoinKind, SelectItem, SelectStatement,
    UpdateStatement,
};

use super::place::{split_where, take_locking_correlated};
use super::select_from;
use crate::{Engine, EngineError};

impl Engine {
    pub(in crate::locks) fn lock_correlated_update(
        &mut self,
        u: &mut UpdateStatement,
    ) -> Result<(), EngineError> {
        let mut target = select_from(&u.table, u.table_qualified, u.alias.as_deref())?;
        let mut sources = None;
        if let Some(src) = &u.from_sources {
            if let Some(f) = target.from.as_mut() {
                f.joins.push(FromJoin {
                    kind: JoinKind::Cross,
                    table: src.from.primary.clone(),
                    on: None,
                    using_cols: None,
                    natural: false,
                    comma: true,
                });
                f.joins.extend(src.from.joins.iter().cloned());
            }
            sources.clone_from(&src.sub_where);
        }
        let mut changed = Vec::new();
        for (_, e) in &mut u.assignments {
            changed.extend(take_locking_correlated(e));
        }
        changed.extend(returning(u.returning.as_mut()));
        let (in_where, others) = split_where(u.where_.as_mut());
        let runs = Runs {
            target,
            all: both(u.where_.clone(), sources.clone()),
            others: both(others, sources),
            in_where,
            changed,
        };
        self.lock_dml_runs(&mut u.ctes, runs)
    }

    pub(in crate::locks) fn lock_correlated_delete(
        &mut self,
        d: &mut DeleteStatement,
    ) -> Result<(), EngineError> {
        let target = select_from(&d.table, d.table_qualified, d.alias.as_deref())?;
        let changed = returning(d.returning.as_mut());
        let (in_where, others) = split_where(d.where_.as_mut());
        let runs = Runs {
            target,
            all: d.where_.clone(),
            others,
            in_where,
            changed,
        };
        self.lock_dml_runs(&mut d.ctes, runs)
    }

    fn lock_dml_runs(
        &mut self,
        ctes: &mut [spg_sql::ast::Cte],
        runs: Runs,
    ) -> Result<(), EngineError> {
        for cte in ctes.iter_mut() {
            if let CteBody::Select(body) = &mut cte.body {
                self.lock_correlated(body)?;
            }
        }
        let names: Vec<String> = ctes.iter().map(|c| c.name.clone()).collect();
        let mut rows = runs.target;
        rows.ctes = ctes.to_vec();
        rows.where_ = runs.others;
        self.lock_runs(runs.in_where, &rows, &names)?;
        rows.where_ = runs.all;
        self.lock_runs(runs.changed, &rows, &names)
    }
}

/// The target rows and the subqueries that run for them.
struct Runs {
    target: SelectStatement,
    /// The whole condition: the rows SET and RETURNING run for.
    all: Option<Expr>,
    /// The conditions without a locking subquery: the rows WHERE's
    /// locking subqueries run for.
    others: Option<Expr>,
    in_where: Vec<SelectStatement>,
    changed: Vec<SelectStatement>,
}

fn returning(items: Option<&mut Vec<SelectItem>>) -> Vec<SelectStatement> {
    let mut found = Vec::new();
    for it in items.into_iter().flatten() {
        if let SelectItem::Expr { expr, .. } = it {
            found.extend(take_locking_correlated(expr));
        }
    }
    found
}

fn both(a: Option<Expr>, b: Option<Expr>) -> Option<Expr> {
    match (a, b) {
        (Some(a), Some(b)) => Some(crate::locks::nested::and(a, b)),
        (a, b) => a.or(b),
    }
}
