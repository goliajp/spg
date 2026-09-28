//! A correlated subquery whose own SELECT locks.
//!
//! PostgreSQL 18.6 runs it once per row it is evaluated for and locks the
//! rows each run returns. Where it sits decides those rows: in the select
//! list, the rows the query emits (`… ORDER BY k LIMIT 1` evaluates it
//! once); in WHERE or a join's ON, the rows that pass the other conditions;
//! in HAVING, every group; in ORDER BY, every row sorted; in UPDATE or
//! DELETE, the target rows. SPG asks the same question: each such
//! subquery, reduced to the identities of the rows it returns, is
//! gathered with `string_agg` over the rows it would run for — through
//! every enclosing subquery, however deep — and those rows are locked.

mod dml;
mod place;

pub(super) use place::take_locking_correlated;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, LockingClause, SelectItem, SelectStatement};

use super::relations::{Exposed, parse_select};
use crate::{Engine, EngineError};
use place::{clear_locking_correlated, inside};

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
        for (rows, subs) in place::placements(sel) {
            self.lock_runs(subs, &rows, &ctes)?;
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
            for (lock, keys, texts) in self.sub_texts(sub, ctes)? {
                let mut probe = rows.clone();
                // Only the identities: the select list may call nextval()
                // or anything else that must run once.
                probe.items = texts
                    .into_iter()
                    .map(|expr| SelectItem::Expr { expr, alias: None })
                    .collect();
                self.lock_probe_rows(&probe, &keys, &lock)?;
            }
        }
        Ok(())
    }

    /// For a locking subquery, its clause, the relations it locks, and per
    /// relation an expression giving the identities one run returns, joined
    /// with `;`. For a subquery that only holds locking ones deeper down,
    /// the same for each of those, gathered over the rows it runs them for.
    fn sub_texts(
        &mut self,
        sub: SelectStatement,
        ctes: &[String],
    ) -> Result<Vec<(LockingClause, Vec<String>, Vec<Expr>)>, EngineError> {
        let Some(lock) = sub.locking.as_deref().cloned() else {
            let mut carrier = sub;
            let mut out = Vec::new();
            for (rows, inner) in place::placements(&mut carrier) {
                for s in inner {
                    for (lock, keys, texts) in self.sub_texts(s, ctes)? {
                        let texts = texts
                            .into_iter()
                            .map(|t| gathered(&rows, t))
                            .collect::<Result<_, _>>()?;
                        out.push((lock, keys, texts));
                    }
                }
            }
            return Ok(out);
        };
        self.validate_locking_clause(&sub)?;
        let mut body = sub;
        body.locking = None;
        let mut exposed = Exposed::default();
        let ids = self.expose_rows(&mut body, &lock.of_tables, &lock, ctes, &mut exposed)?;
        place::pin_order_by(&mut body);
        let texts = ids
            .into_iter()
            .map(|id| {
                let text = spg_sql::parser::parse_expression(&alloc::format!("({id})::text"))
                    .map_err(EngineError::Parse)?;
                gathered(&body, text)
            })
            .collect::<Result<_, _>>()?;
        Ok(alloc::vec![(lock, exposed.keys, texts)])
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

/// `text` for every row `rows` produces, `;`-joined.
fn gathered(rows: &SelectStatement, text: Expr) -> Result<Expr, EngineError> {
    let mut each = rows.clone();
    each.items = alloc::vec![SelectItem::Expr {
        expr: text,
        alias: Some(String::from("__spg_lock_ids")),
    }];
    spg_sql::parser::parse_expression(&alloc::format!(
        "(SELECT string_agg(__spg_lock_ids, ';') FROM ({each}) AS __spg_lock_q)"
    ))
    .map_err(EngineError::Parse)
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
