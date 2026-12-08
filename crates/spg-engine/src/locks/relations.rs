//! A locking clause over anything but one plain table.
//!
//! PostgreSQL 18.6 locks, for each relation the clause covers (every one in
//! FROM, or those `OF` names), the rows of that relation in the tuples the
//! query returns — after WHERE, ORDER BY and LIMIT. A derived table or a
//! view it can merge into the query is covered the same way, down to the
//! tables it reads; one it cannot merge (it has LIMIT or OFFSET) has every
//! row it returns locked. Functions and VALUES lists have no rows to lock
//! and are passed over without a word.
//!
//! SPG's executors do not carry which base row a result tuple came from,
//! so the pass asks for it: each covered table is read through
//! `(SELECT *, ctid AS … FROM t)` under its own name, the identities are
//! carried out through any derived table as extra columns, the query runs
//! with those appended, and each tuple's rows are locked in result order.
//! Under SKIP LOCKED a row another transaction holds is left out of its
//! table for the rest of the statement and the query is asked again, so
//! the tuples it returns are made of rows this pass locked.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FromClause, LockingClause, SelectItem, SelectStatement, TableRef};
use spg_storage::Value;

use super::{LockMode, LockOutcome, WaitPolicy};
use crate::{Engine, EngineError};

const ROW_ID: &str = "__spg_lock_row";

/// The relations a probe carries identities for, in the order its trailing
/// columns hold them, and a counter for fresh column names.
#[derive(Default)]
pub(super) struct Exposed {
    pub(super) keys: Vec<String>,
    fresh: usize,
}

impl Engine {
    /// `stmt`'s own locking clause, when its FROM is anything but one plain
    /// table.
    pub(crate) fn lock_result_rows(
        &mut self,
        stmt: &SelectStatement,
        lock: &LockingClause,
    ) -> Result<(), EngineError> {
        let mut probe = stmt.clone();
        probe.locking = None;
        let mut exposed = Exposed::default();
        let ids = self.expose_rows(&mut probe, &lock.of_tables, lock, &[], &mut exposed)?;
        if ids.is_empty() {
            return Ok(());
        }
        // Only the identities: the select list may call nextval() or
        // anything else that must run once.
        probe.items = ids
            .into_iter()
            .map(|expr| SelectItem::Expr { expr, alias: None })
            .collect();
        self.lock_probe_rows(&probe, &exposed.keys, lock)
    }

    /// Rewrites `sel`'s FROM so that every relation `lock` covers carries
    /// its row identity, and returns one expression per identity in `sel`'s
    /// scope, in the order their tables were pushed on `exposed`.
    pub(super) fn expose_rows(
        &mut self,
        sel: &mut SelectStatement,
        of: &[String],
        lock: &LockingClause,
        outer_ctes: &[String],
        exposed: &mut Exposed,
    ) -> Result<Vec<Expr>, EngineError> {
        let mut ctes = outer_ctes.to_vec();
        ctes.extend(sel.ctes.iter().map(|c| c.name.clone()));
        let mut ids = Vec::new();
        let Some(from) = sel.from.as_mut() else {
            return Ok(ids);
        };
        let nullable = nullable_sides(from);
        let refs =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in refs {
            let shown = shown(t);
            if !of.is_empty() && !of.iter().any(|n| n.eq_ignore_ascii_case(&shown)) {
                continue;
            }
            if t.lateral_subquery.is_none() {
                if !names_a_relation(t) || (!t.qualified && ctes.iter().any(|c| *c == t.name)) {
                    continue;
                }
                if let Some((body, columns)) = self.view_body(&t.name, t.qualified)? {
                    t.lateral_subquery = Some(Box::new(body));
                    t.unnest_column_aliases = columns;
                    read_as(t, &shown);
                } else if self.active_catalog().get(&t.name).is_some() {
                    refuse_nullable(&nullable, &shown, lock)?;
                    let cat = self.active_catalog();
                    let key = crate::bind_names::written_key(cat, t.name.clone(), t.qualified);
                    let n = exposed.fresh;
                    exposed.fresh += 1;
                    let inner = alloc::format!(
                        "SELECT *, ctid AS {ROW_ID}{n}, ctid, xmin, xmax, cmin, cmax, tableoid FROM {}",
                        spg_sql::namespace::written_sql(&t.name, t.qualified)
                    );
                    exposed.keys.push(key);
                    t.lateral_subquery = Some(Box::new(parse_select(&inner)?));
                    read_as(t, &shown);
                    ids.push(column(&shown, n)?);
                    continue;
                } else {
                    continue;
                }
            }
            refuse_nullable(&nullable, &shown, lock)?;
            let whole = LockingClause {
                strength: lock.strength,
                of_tables: Vec::new(),
                policy: lock.policy,
            };
            ids.extend(self.expose_derived(t, &shown, &[], &whole, &ctes, exposed)?);
        }
        Ok(ids)
    }

    /// A derived table `t` that `lock` covers (its `of` naming relations
    /// inside it). One PG cannot merge has every row it returns locked here
    /// and nothing to expose; otherwise its tables' identities are carried
    /// out as extra columns and returned in the enclosing scope.
    pub(super) fn expose_derived(
        &mut self,
        t: &mut TableRef,
        shown: &str,
        of: &[String],
        lock: &LockingClause,
        ctes: &[String],
        exposed: &mut Exposed,
    ) -> Result<Vec<Expr>, EngineError> {
        let Some(inner) = t.lateral_subquery.as_deref_mut() else {
            return Ok(Vec::new());
        };
        self.validate_lock_over(inner, lock)?;
        // A column-name list renames by position, and a `*` that picked up
        // an identity column would shift it; such a table is locked whole,
        // which holds more rows than PG but never fewer.
        let star = inner
            .items
            .iter()
            .any(|i| matches!(i, SelectItem::Wildcard | SelectItem::QualifiedWildcard(_)));
        if inner.limit.is_some()
            || inner.offset.is_some()
            || (star && !t.unnest_column_aliases.is_empty())
        {
            let mut whole = inner.clone();
            whole.locking = Some(Box::new(LockingClause {
                strength: lock.strength,
                of_tables: of.to_vec(),
                policy: lock.policy,
            }));
            self.run_locking_prepass(&whole)?;
            return Ok(Vec::new());
        }
        let inner_ids = self.expose_rows(inner, of, lock, ctes, exposed)?;
        let mut ids = Vec::with_capacity(inner_ids.len());
        for expr in inner_ids {
            let n = exposed.fresh;
            exposed.fresh += 1;
            inner.items.push(SelectItem::Expr {
                expr,
                alias: Some(alloc::format!("{ROW_ID}{n}")),
            });
            ids.push(column(shown, n)?);
        }
        Ok(ids)
    }

    /// Runs `probe`, whose last columns hold the identities of `keys`, and
    /// locks each result tuple's rows; under SKIP LOCKED, leaves the held
    /// ones out and asks again.
    pub(super) fn lock_probe_rows(
        &mut self,
        probe: &SelectStatement,
        keys: &[String],
        lock: &LockingClause,
    ) -> Result<(), EngineError> {
        use spg_sql::ast::{LockStrength as LS, LockWait as LW};
        let mode = match lock.strength {
            LS::KeyShare => LockMode::KeyShare,
            LS::Share => LockMode::Share,
            LS::NoKeyUpdate => LockMode::NoKeyUpdate,
            LS::Update => LockMode::Exclusive,
        };
        let policy = match lock.policy {
            LW::Wait => WaitPolicy::Wait,
            LW::NoWait => WaitPolicy::NoWait,
            LW::SkipLocked => WaitPolicy::SkipLocked,
        };
        let stmt_version = self
            .current_tx
            .and_then(|tx| self.tx_writer_versions.get(&tx).copied())
            .unwrap_or_else(|| self.writer_version_for_current_stmt());
        let version = self.lock_identity(stmt_version);
        loop {
            let crate::QueryResult::Rows { rows, .. } =
                self.exec_select_cancel(probe, crate::CancelToken::none())?
            else {
                return Ok(());
            };
            let mut skipped: Vec<(usize, usize)> = Vec::new();
            for row in &rows {
                let first = row.values.len() - keys.len();
                for (i, key) in keys.iter().enumerate() {
                    for idx in row_positions(row.values.get(first + i)) {
                        let Some(table) = self.active_catalog().get(key) else {
                            continue;
                        };
                        let rel = table.rel_id();
                        let Some(rid) = table.rowids().get(idx).copied() else {
                            continue;
                        };
                        match self.acquire_row_lock(rel, rid, mode, version, policy) {
                            LockOutcome::Granted => {}
                            LockOutcome::Skip => skipped.push((i, idx)),
                            LockOutcome::NotAvailable => {
                                return Err(EngineError::Unsupported(alloc::format!(
                                    "could not obtain lock on row in relation \"{}\"",
                                    spg_sql::namespace::bare_of(key)
                                )));
                            }
                            LockOutcome::Deadlock { victim } if victim == version => {
                                return Err(EngineError::LockDeadlock);
                            }
                            LockOutcome::WouldBlock { .. } | LockOutcome::Deadlock { .. } => {
                                return Err(EngineError::LockWouldBlock);
                            }
                        }
                    }
                }
            }
            if skipped.is_empty() {
                return Ok(());
            }
            for (i, idx) in skipped {
                let key = &keys[i];
                match self.lock_skip_rows.iter_mut().find(|(t, _)| t == key) {
                    Some((_, set)) => {
                        set.insert(idx);
                    }
                    None => self
                        .lock_skip_rows
                        .push((key.clone(), core::iter::once(idx).collect())),
                }
            }
        }
    }

    /// A view's body as the statement that reads it would run it, and its
    /// column-name list.
    fn view_body(
        &self,
        name: &str,
        qualified: bool,
    ) -> Result<Option<(SelectStatement, Vec<String>)>, EngineError> {
        let Some(view) = self.active_catalog().view_written(name, qualified) else {
            return Ok(None);
        };
        let columns = view.columns.clone();
        let mut parsed =
            spg_sql::parser::parse_stored_statement(&view.body).map_err(EngineError::Parse)?;
        self.preprocess(&mut parsed);
        let spg_sql::ast::Statement::Select(body) = parsed else {
            return Ok(None);
        };
        Ok(Some((body, columns)))
    }
}

/// The row positions a probe column names: one identity, or, from a
/// correlated subquery, the text of each identity it returned, `;`-joined.
fn row_positions(v: Option<&Value<'_>>) -> Vec<usize> {
    match v {
        Some(Value::Tid(_, n)) => alloc::vec![*n as usize - 1],
        Some(Value::Text(t)) => t
            .split(';')
            .filter_map(|t| {
                let (_, n) = t.trim_matches(|c| c == '(' || c == ')').split_once(',')?;
                n.parse::<usize>().ok()?.checked_sub(1)
            })
            .collect(),
        // An outer join's missing side has no row to lock.
        _ => Vec::new(),
    }
}

/// The name the query calls `t` by.
pub(super) fn shown(t: &TableRef) -> String {
    t.alias
        .clone()
        .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&t.name)))
}

/// `t` names a table or a view rather than a function or a VALUES list.
fn names_a_relation(t: &TableRef) -> bool {
    use spg_sql::ast::FromItemKind as K;
    matches!(t.kind(), K::Relation | K::Subquery | K::ScalarFn)
}

/// `t`, now a derived table, keeps the name the query calls it by.
fn read_as(t: &mut TableRef, shown: &str) {
    t.alias = Some(String::from(shown));
    t.name = String::from("subquery");
    t.qualified = false;
}

/// The names on the side of an outer join that may be NULL: a LEFT JOIN's
/// right table, everything left of a RIGHT JOIN, both sides of a FULL one.
pub(super) fn nullable_sides(from: &FromClause) -> Vec<String> {
    use spg_sql::ast::JoinKind as K;
    let mut nullable: Vec<String> = Vec::new();
    let mut seen: Vec<String> = alloc::vec![shown(&from.primary)];
    for j in &from.joins {
        let right = shown(&j.table);
        match j.kind {
            K::Left => nullable.push(right.clone()),
            K::Right => nullable.extend(seen.iter().cloned()),
            K::FullOuter => {
                nullable.extend(seen.iter().cloned());
                nullable.push(right.clone());
            }
            _ => {}
        }
        seen.push(right);
    }
    nullable
}

fn refuse_nullable(
    nullable: &[String],
    shown: &str,
    lock: &LockingClause,
) -> Result<(), EngineError> {
    if nullable.iter().any(|n| n.eq_ignore_ascii_case(shown)) {
        return Err(EngineError::Unsupported(alloc::format!(
            "{} cannot be applied to the nullable side of an outer join",
            super::lock_verb(lock.strength)
        )));
    }
    Ok(())
}

fn column(shown: &str, n: usize) -> Result<Expr, EngineError> {
    let text = alloc::format!("\"{}\".{ROW_ID}{n}", shown.replace('"', "\"\""));
    spg_sql::parser::parse_expression(&text).map_err(EngineError::Parse)
}

pub(super) fn parse_select(sql: &str) -> Result<SelectStatement, EngineError> {
    match spg_sql::parser::parse_stored_statement(sql).map_err(EngineError::Parse)? {
        spg_sql::ast::Statement::Select(s) => Ok(s),
        _ => Err(EngineError::Unsupported(alloc::format!(
            "not a SELECT: {sql}"
        ))),
    }
}
