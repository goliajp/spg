//! 9.2.0 — which statements may run in a read section.
//!
//! A statement inside an open transaction works on its transaction's own
//! catalog; other connections' statements can run next to it, sharing the
//! committed database read-only. That holds only for a statement that
//! writes nothing BUT its transaction's catalog. Most do. What does not:
//!
//! - a sequence (`nextval`, `setval`, a `nextval` default, an identity or
//!   auto-increment column): the counter lives in the committed catalog,
//!   outside any transaction, as PostgreSQL's does;
//! - `set_config`, the large-object calls and the replication-slot calls,
//!   which record what they did in the committed database;
//! - a trigger, a rule or a user-defined function, which can do any of the
//!   above;
//! - an incrementally maintained materialized view over the table, whose
//!   delta buffer is the committed database's;
//! - a write that cascades through a foreign key (a DELETE of a parent
//!   whose children say `ON DELETE CASCADE / SET NULL / SET DEFAULT`, an
//!   UPDATE of one whose children say so `ON UPDATE`) or routes into a
//!   partition, where the tables it reaches are not the one it names;
//! - DDL, COPY, MERGE, EXPLAIN (ANALYZE runs the statement), COMMIT and
//!   ROLLBACK (they install or discard the transaction's catalog, and a
//!   ROLLBACK carries the sequence and auto-increment counters the
//!   transaction moved into the committed catalog).
//!
//! BEGIN, SAVEPOINT, RELEASE, ROLLBACK TO SAVEPOINT and SET TRANSACTION
//! touch only the transaction's own catalog and the shared registries.
//! Outside a transaction a statement may share the committed database when
//! it only reads it: a SELECT, SHOW, or a SET of the session's own
//! settings, calling no function that writes. A locking SELECT (`FOR
//! UPDATE` / `FOR SHARE` …) outside a transaction marks the rows it locks
//! in the committed database, so it is not one of them.
//!
//! The engine decides before the statement does anything and answers
//! [`crate::EngineError::NeedsWriteSection`] for these; the host runs it
//! again in a write section, where it behaves exactly as before 9.2.0.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, OnConflictAction, Statement};
use spg_storage::FkAction;

use crate::transaction::{TxStmtClass, classify_stmt_for_tx};

/// 9.2.0 — what classifying one statement for its section found.
///
/// A statement is asked several questions on its way in — may it run next
/// to readers, in a row section, in place; must it be logged as text — and
/// each question walked its whole expression tree again (whether it calls
/// a function that writes) and scanned every table's foreign keys, rules
/// and partitions (whether its writes stay in its tables): three or four
/// walks per statement, about 4% of sentori's ingest transaction. The
/// answers do not change while one statement is classified, so they are
/// worked out once, here, and the questions read them.
pub(crate) struct SectionFacts {
    class: TxStmtClass,
    /// An expression calls a user-defined function or a built-in that
    /// writes the committed database.
    calls_writer: bool,
    /// A locking clause, at the top level or nested.
    locks_rows: bool,
    /// For DML: it changes nothing but the rows of the tables it names.
    only_its_tables: bool,
}

impl crate::Engine {
    /// [`SectionFacts`] for `stmt` (only read; `&mut` for the walkers).
    pub(crate) fn section_facts(&self, stmt: &mut Statement) -> SectionFacts {
        let class = classify_stmt_for_tx(stmt);
        // Each walk only for the classes whose questions read it.
        let calls_writer = matches!(class, TxStmtClass::ReadOnly | TxStmtClass::Dml(_))
            && self.statement_calls_a_writer(stmt);
        let locks_rows = matches!(class, TxStmtClass::ReadOnly) && statement_locks_rows(stmt);
        let only_its_tables = match &class {
            TxStmtClass::Dml(tables) => !calls_writer && self.writes_stay_in(stmt, tables),
            _ => false,
        };
        SectionFacts {
            class,
            calls_writer,
            locks_rows,
            only_its_tables,
        }
    }

    /// May `stmt` run while other statements share the committed database?
    /// `stmt` is only read; it is `&mut` because the expression walkers
    /// are.
    pub(crate) fn runs_in_a_read_section(&self, stmt: &mut Statement) -> bool {
        let facts = self.section_facts(stmt);
        self.runs_in_a_read_section_with(stmt, &facts)
    }

    /// [`Self::runs_in_a_read_section`] from facts already worked out.
    pub(crate) fn runs_in_a_read_section_with(&self, stmt: &Statement, f: &SectionFacts) -> bool {
        if self.own_open_tx().is_some() {
            self.runs_inside_a_transaction(stmt, f)
        } else {
            Self::runs_outside_a_transaction(stmt, f)
        }
    }

    fn runs_outside_a_transaction(stmt: &Statement, f: &SectionFacts) -> bool {
        match &f.class {
            TxStmtClass::TxControl => matches!(stmt, Statement::Begin(_)),
            TxStmtClass::ReadOnly if matches!(stmt, Statement::Explain { .. }) => false,
            TxStmtClass::ReadOnly => !f.calls_writer && !f.locks_rows,
            TxStmtClass::Dml(_) | TxStmtClass::Other => false,
        }
    }

    fn runs_inside_a_transaction(&self, stmt: &Statement, f: &SectionFacts) -> bool {
        // 9.2.0 (N4) — an in-place transaction writes the committed tables,
        // and taking a savepoint back writes them too. (L1) An UPDATE or
        // INSERT that a row section would take works out its write here
        // and latches its table only to make it (`latched_update`).
        if self.own_tx_in_place() {
            match &f.class {
                TxStmtClass::Dml(_) => {
                    return matches!(stmt, Statement::Update(_) | Statement::Insert(_))
                        && self.row_section_keys_with(f).is_some();
                }
                TxStmtClass::Other => return false,
                _ if matches!(stmt, Statement::RollbackToSavepoint(_)) => return false,
                _ => {}
            }
        }
        let tables: &[String] = match &f.class {
            // EXPLAIN is classed read-only for the rebase, but ANALYZE
            // runs the statement it explains.
            TxStmtClass::ReadOnly if matches!(stmt, Statement::Explain { .. }) => return false,
            TxStmtClass::ReadOnly => &[],
            TxStmtClass::Dml(tables) => tables,
            TxStmtClass::TxControl => {
                // 9.2.0 (N4c) — and an in-place COMMIT the host splits.
                return matches!(
                    stmt,
                    Statement::Begin(_)
                        | Statement::Savepoint(_)
                        | Statement::ReleaseSavepoint(_)
                        | Statement::RollbackToSavepoint(_)
                        | Statement::SetTransaction { .. }
                ) || matches!(stmt, Statement::Commit)
                    && self.commit_runs_next_to_readers();
            }
            TxStmtClass::Other => return false,
        };
        // 9.2.0 (S1) — a transaction logged as its rows can only write
        // tables whose rows a log reader can name; for any other, the host
        // logs the rows so far and goes on logging statements, which is
        // what the write section is for. A read-only statement writes no
        // table, and passes when it calls no writer.
        let stays = if tables.is_empty() {
            !f.calls_writer
        } else {
            f.only_its_tables
        };
        stays && (!self.own_tx_row_redo() || self.tables_are_row_expressible(tables))
    }

    /// 9.2.0 (S2) — does `stmt`, run outside a transaction, write nothing
    /// but rows of tables a log reader can name, so that its rows can be
    /// logged instead of its text?
    pub(crate) fn writes_only_expressible_rows(&self, stmt: &mut Statement) -> bool {
        let facts = self.section_facts(stmt);
        self.writes_only_expressible_rows_with(&facts)
    }

    fn writes_only_expressible_rows_with(&self, f: &SectionFacts) -> bool {
        let TxStmtClass::Dml(tables) = &f.class else {
            return false;
        };
        !tables.is_empty() && f.only_its_tables && self.tables_are_row_expressible(tables)
    }

    /// 9.2.0 (S1) — must `stmt`, run in a transaction logged as its rows,
    /// be logged as a statement: it changes something its rows cannot say
    /// (a sequence, a setting a call records, a large object, the schema)?
    pub(crate) fn needs_statement_log_with(&self, f: &SectionFacts) -> bool {
        match &f.class {
            TxStmtClass::TxControl => false,
            TxStmtClass::ReadOnly => f.calls_writer,
            TxStmtClass::Dml(_) => !self.writes_only_expressible_rows_with(f),
            TxStmtClass::Other => true,
        }
    }

    /// 9.2.0 (N4) — may an in-place transaction run `stmt` and stay in
    /// place: it reads, controls the transaction, or changes nothing but
    /// rows it stamps.
    pub(crate) fn stays_in_place_with(&self, f: &SectionFacts) -> bool {
        match &f.class {
            TxStmtClass::ReadOnly | TxStmtClass::TxControl => true,
            TxStmtClass::Dml(_) => self.writes_only_stamped_rows_with(f),
            TxStmtClass::Other => false,
        }
    }

    /// 9.2.0 (N1) — does `stmt` change nothing but rows it stamps with its
    /// version, so that its version alone can take it back? A cold-tier
    /// row's delete edits a locator and leaves no stamp.
    pub(crate) fn writes_only_stamped_rows_with(&self, f: &SectionFacts) -> bool {
        let TxStmtClass::Dml(tables) = &f.class else {
            return false;
        };
        let cat = self.active_catalog();
        !tables.is_empty()
            && tables
                .iter()
                .all(|t| cat.get(t).is_some_and(|t| !t.has_cold_rows_fast()))
            && f.only_its_tables
    }

    /// 9.2.0 (N3) — the catalog keys of the tables `stmt` writes, when it
    /// may run in a row section: it writes only rows a log reader can
    /// name — rows it stamps, since a table with cold-tier rows is not one
    /// of them — outside a transaction or (N4) inside one, whose versions
    /// take them back. (A transaction that does not write in place runs
    /// such a statement next to readers, on its own copy, and never asks.)
    /// `None` for anything else.
    pub(crate) fn row_section_keys(&self, stmt: &mut Statement) -> Option<Vec<String>> {
        let facts = self.section_facts(stmt);
        self.row_section_keys_with(&facts)
    }

    /// [`Self::row_section_keys`] from facts already worked out.
    pub(crate) fn row_section_keys_with(&self, f: &SectionFacts) -> Option<Vec<String>> {
        if !self.mvcc_inplace || !self.writes_only_expressible_rows_with(f) {
            return None;
        }
        let TxStmtClass::Dml(tables) = &f.class else {
            return None;
        };
        let cat = self.active_catalog();
        tables
            .iter()
            .map(|t| cat.get(t).map(|t| t.schema().name.clone()))
            .collect()
    }

    /// 9.2.0 (N3) — may `stmt` run in the row section this handle holds?
    /// A read may; a write only if it is one a row section takes and
    /// every table it writes is latched.
    pub(crate) fn fits_the_row_section_with(
        &self,
        stmt: &Statement,
        f: &SectionFacts,
        latched: &[String],
    ) -> bool {
        if matches!(f.class, TxStmtClass::ReadOnly) && !matches!(stmt, Statement::Explain { .. }) {
            return !f.calls_writer && !f.locks_rows;
        }
        self.row_section_keys_with(f)
            .is_some_and(|keys| keys.iter().all(|k| latched.contains(k)))
    }

    fn tables_are_row_expressible(&self, tables: &[String]) -> bool {
        let cat = self.active_catalog();
        tables.iter().all(|t| {
            cat.get(t)
                .is_some_and(crate::row_redo::table_is_row_expressible)
        })
    }

    /// Does `stmt` change nothing but the rows of `tables` through them —
    /// no sequence, trigger, rule, cascade or partition route? (A
    /// state-changing call is [`SectionFacts::calls_writer`].)
    fn writes_stay_in(&self, stmt: &Statement, tables: &[String]) -> bool {
        let kinds = write_kinds(stmt);
        tables.iter().all(|t| {
            // A target the walk below did not name gets every kind.
            let kind = kinds
                .iter()
                .filter(|(name, _)| name == t)
                .fold(0, |acc, (_, k)| acc | k);
            let kind = if kind == 0 {
                INSERTS | UPDATES | DELETES
            } else {
                kind
            };
            self.table_writes_stay_in_the_transaction(t, kind)
        })
    }

    fn table_writes_stay_in_the_transaction(&self, table: &str, kind: u8) -> bool {
        let cat = self.active_catalog();
        let Some(t) = cat.get(table) else {
            // Not a table this transaction can see (a view, a typo): let
            // the write section answer it as it always did.
            return false;
        };
        let stored = t.schema().name.as_str();
        if cat.triggers().iter().any(|tr| tr.table == stored)
            || cat.rules().iter().any(|r| r.table == stored)
            || self
                .world
                .matview_maintainable
                .values()
                .any(|base| base == stored)
            || crate::partition::has_children(cat, stored)
            || t.schema().partition_role.is_some()
        {
            return false;
        }
        if kind & INSERTS != 0
            && t.schema().columns.iter().any(|c| {
                c.auto_increment
                    || c.identity.is_some()
                    || c.default_text
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains("nextval("))
            })
        {
            return false;
        }
        // A cascading or nulling foreign key reaches another table, but
        // only through the action the statement can fire: inserting a
        // parent row fires none.
        let reaches = |a: FkAction| !matches!(a, FkAction::NoAction | FkAction::Restrict);
        !cat.iter_tables().any(|child| {
            child.schema().foreign_keys.iter().any(|fk| {
                fk.parent_table == stored
                    && ((kind & DELETES != 0 && reaches(fk.on_delete))
                        || (kind & UPDATES != 0 && reaches(fk.on_update)))
            })
        })
    }

    /// Whether any expression of `stmt` calls a user-defined function or a
    /// built-in that writes the committed database.
    fn statement_calls_a_writer(&self, stmt: &mut Statement) -> bool {
        let found = core::cell::Cell::new(false);
        let mut on_expr = |e: &mut Expr| -> Result<(), crate::EngineError> {
            self.expr_calls_a_writer(e, &found);
            Ok(())
        };
        let walked = match stmt {
            Statement::Select(s) => crate::substitute::walk_select_exprs_mut(s, &mut on_expr),
            Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr),
            Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr),
            Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr),
            // SET / SHOW / an empty statement carry no calls that write.
            _ => Ok(()),
        };
        // A walker cannot fail with our callback; if one did, be safe.
        found.get() || walked.is_err()
    }

    fn expr_calls_a_writer(&self, e: &mut Expr, found: &core::cell::Cell<bool>) {
        let _ = e.for_each_node_mut::<crate::EngineError>(
            &mut |node| {
                if let Expr::FunctionCall { name, .. } = node
                    && self.function_writes(name)
                {
                    found.set(true);
                }
                Ok(())
            },
            &mut |sub| {
                crate::substitute::walk_select_exprs_mut(sub, &mut |inner| {
                    self.expr_calls_a_writer(inner, found);
                    Ok(())
                })
            },
        );
    }

    fn function_writes(&self, name: &str) -> bool {
        let bare = spg_sql::namespace::bare_of(name);
        crate::sequence::LOGGED_CALL_NEEDLES.iter().any(|needle| {
            needle
                .strip_suffix(b"(")
                .is_some_and(|n| n.eq_ignore_ascii_case(bare.as_bytes()))
        }) || self
            .active_catalog()
            .functions()
            .values()
            .any(|f| spg_sql::namespace::bare_of(&f.name).eq_ignore_ascii_case(bare))
    }
}

const INSERTS: u8 = 1;
const UPDATES: u8 = 2;
const DELETES: u8 = 4;

/// The tables `stmt` writes and how: its own target and those of its
/// data-modifying CTEs. `ON CONFLICT DO UPDATE` inserts and updates.
fn write_kinds(stmt: &Statement) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let ctes = match stmt {
        Statement::Select(s) => &s.ctes,
        Statement::Insert(i) => {
            out.push((i.table.clone(), insert_kind(i)));
            &i.ctes
        }
        Statement::Update(u) => {
            out.push((u.table.clone(), UPDATES));
            &u.ctes
        }
        Statement::Delete(d) => {
            out.push((d.table.clone(), DELETES));
            &d.ctes
        }
        _ => return out,
    };
    for c in ctes {
        match &c.body {
            CteBody::Insert(i) => out.push((i.table.clone(), insert_kind(i))),
            CteBody::Update(u) => out.push((u.table.clone(), UPDATES)),
            CteBody::Delete(d) => out.push((d.table.clone(), DELETES)),
            CteBody::Select(_) | CteBody::Merge(_) => {}
        }
    }
    out
}

fn insert_kind(i: &spg_sql::ast::InsertStatement) -> u8 {
    match i.on_conflict.as_ref().map(|oc| &oc.action) {
        Some(OnConflictAction::Update { .. }) => INSERTS | UPDATES,
        _ => INSERTS,
    }
}

/// Whether a SELECT, one of its CTEs or one of its subqueries carries a
/// locking clause. Syntactic: a clause SPG does not enforce (see
/// `Engine::lock_nested_subqueries`) counts too, so enforcing it later
/// cannot slip a write into a read section.
fn statement_locks_rows(stmt: &mut Statement) -> bool {
    matches!(stmt, Statement::Select(s) if s.locking.is_some())
        || nested_locking_strength(stmt).is_some()
}

/// 9.2.0 — the strength of the first locking clause below the statement's
/// own top-level SELECT: in a CTE, a FROM subquery, a UNION arm or an
/// expression subquery. `stmt` is only read (the walkers take `&mut`).
pub(crate) fn nested_locking_strength(stmt: &mut Statement) -> Option<spg_sql::ast::LockStrength> {
    let found = core::cell::Cell::new(None);
    let note = |s: &spg_sql::ast::SelectStatement| {
        if found.get().is_none() {
            found.set(first_lock(s));
        }
    };
    if let Statement::Select(s) = stmt {
        let top = s.locking.take();
        note(s);
        s.locking = top;
    }
    let mut on_expr = |e: &mut Expr| -> Result<(), crate::EngineError> {
        e.for_each_node_mut::<crate::EngineError>(&mut |_| Ok(()), &mut |sub| {
            note(sub);
            Ok(())
        })
    };
    let _ = match stmt {
        Statement::Select(s) => crate::substitute::walk_select_exprs_mut(s, &mut on_expr),
        Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr),
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr),
        _ => Ok(()),
    };
    found.get()
}

/// The first locking clause of `s` itself or below it (FROM subqueries,
/// UNION arms, CTEs).
fn first_lock(s: &spg_sql::ast::SelectStatement) -> Option<spg_sql::ast::LockStrength> {
    if let Some(l) = &s.locking {
        return Some(l.strength);
    }
    if let Some(f) = &s.from {
        for t in core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)) {
            if let Some(q) = t.lateral_subquery.as_deref()
                && let Some(l) = first_lock(q)
            {
                return Some(l);
            }
        }
    }
    s.unions
        .iter()
        .find_map(|(_, q)| first_lock(q))
        .or_else(|| {
            s.ctes.iter().find_map(|c| match &c.body {
                CteBody::Select(q) => first_lock(q),
                _ => None,
            })
        })
}
