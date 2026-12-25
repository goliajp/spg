//! When a data-modifying WITH query runs: before the statement when the
//! statement reads it, through another WITH query or itself, and after it
//! otherwise, as PostgreSQL runs one nothing reads once the statement is
//! done. A VOLATILE function the statement calls sees which.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody};

use crate::transition_tables::HeldRows;
use crate::{Engine, EngineError, QueryResult};

/// The names `body` reads.
fn reads_of(body: &CteBody) -> BTreeSet<String> {
    let mut into = BTreeSet::new();
    match body {
        CteBody::Select(s) => crate::acl::collect_read_tables(s, &mut into),
        CteBody::Insert(i) => super::collect_insert_reads(i, &mut into),
        CteBody::Update(u) => super::collect_update_reads(u, &mut into),
        CteBody::Delete(d) => super::collect_delete_reads(d, &mut into),
        CteBody::Merge(m) => super::collect_merge_reads(m, &mut into),
    }
    into
}

/// The CTEs of `ctes` that `from` read, through each other too.
fn reached_from(ctes: &[Cte], from: BTreeSet<String>) -> BTreeSet<String> {
    let is_cte = |r: &String| ctes.iter().any(|c| c.name.eq_ignore_ascii_case(r));
    let mut reached: BTreeSet<String> = from.into_iter().filter(is_cte).collect();
    loop {
        let has = |n: &String| reached.iter().any(|r| r.eq_ignore_ascii_case(n));
        let more: Vec<String> = (ctes.iter())
            .filter(|c| has(&c.name))
            .flat_map(|c| reads_of(&c.body))
            .filter(|r| is_cte(r) && !has(r))
            .collect();
        if more.is_empty() {
            return reached;
        }
        reached.extend(more);
    }
}

/// `ctes` as those that run before the statement, reading `reads`, and
/// those after it: the data-modifying ones nothing reads, with what they
/// read. A query nothing reads does not run at all.
pub(super) fn split(ctes: &[Cte], reads: &BTreeSet<String>) -> (Vec<Cte>, Vec<Cte>) {
    // a release before 9.2.0 ran each before the statement
    if crate::replay_mode::older_release() {
        return (ctes.to_vec(), Vec::new());
    }
    let now = reached_from(ctes, reads.clone());
    let has = |set: &BTreeSet<String>, c: &Cte| set.iter().any(|n| n.eq_ignore_ascii_case(&c.name));
    let unread: BTreeSet<String> = (ctes.iter())
        .filter(|c| c.body.is_modifying() && !has(&now, c))
        .map(|c| c.name.clone())
        .collect();
    // what runs before stays installed for what runs after
    let mut later = reached_from(ctes, unread);
    later.retain(|n| !now.iter().any(|r| r.eq_ignore_ascii_case(n)));
    let pick = |set: &BTreeSet<String>| ctes.iter().filter(|c| has(set, c)).cloned().collect();
    (pick(&now), pick(&later))
}

impl Engine {
    /// [`Self::install_cte_temps_then`]; every part reads as of the
    /// statement's start when a WITH query writes.
    pub(super) fn run_with_cte_temps<T>(
        &mut self,
        ctes: &[spg_sql::ast::Cte],
        reads: &alloc::collections::BTreeSet<String>,
        body: impl FnOnce(&mut Engine) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let modifying = ctes.iter().any(|c| c.body.is_modifying());
        let (now, later) = split(ctes, reads);
        self.reading_as_of_now(modifying, |e| {
            e.install_cte_temps_then(&now, |e| {
                let done = body(e)?;
                if !later.is_empty() {
                    let unread = |_: &mut Engine| {
                        Ok(QueryResult::CommandOk {
                            affected: 0,
                            modified_catalog: false,
                        })
                    };
                    e.install_cte_temps_then(&later, unread)?;
                }
                Ok(done)
            })
        })
    }

    /// Each CTE as a temp table on the active catalog (a modifying body run
    /// through `self`), then `body`, then the temp tables dropped whatever `body` returned.
    pub(super) fn install_cte_temps_then<T, F>(
        &mut self,
        ctes: &[spg_sql::ast::Cte],
        body: F,
    ) -> Result<T, EngineError>
    where
        F: FnOnce(&mut Engine) -> Result<T, EngineError>,
    {
        // a modifying body's target is a real relation, never a sibling CTE
        // (PG: does not exist); checked before any temp table is installed
        for cte in ctes {
            let body_target = match &cte.body {
                spg_sql::ast::CteBody::Select(_) => None,
                spg_sql::ast::CteBody::Insert(i) => Some(i.table.as_str()),
                spg_sql::ast::CteBody::Update(u) => Some(u.table.as_str()),
                spg_sql::ast::CteBody::Delete(d) => Some(d.table.as_str()),
                spg_sql::ast::CteBody::Merge(m) => Some(m.target.as_str()),
            };
            if let Some(t) = body_target {
                self.guard_dml_target_not_cte(t, ctes)?;
            }
        }
        // each CTE in declaration order, its rows the temp table's
        let mut installed: alloc::vec::Vec<String> = alloc::vec::Vec::with_capacity(ctes.len());
        for cte in ctes {
            if self.active_catalog().get(&cte.name).is_some() {
                self.drop_cte_temps(&installed);
                return Err(EngineError::Unsupported(alloc::format!(
                    "CTE name {:?} shadows an existing table; rename the CTE",
                    cte.name
                )));
            }
            let held = HeldRows::of(self.active_catalog(), cte);
            let read = held.as_ref().map_or(cte, |h| &h.columns);
            let result = self.materialise_one_cte_to_temp(read);
            let (columns, rows) = match result {
                Ok(out) => out,
                Err(e) => {
                    self.drop_cte_temps(&installed);
                    return Err(e);
                }
            };
            let inferred = crate::select::infer_column_types(&columns, &rows);
            let mut columns = inferred;
            if !cte.column_overrides.is_empty() {
                if cte.column_overrides.len() != columns.len() {
                    self.drop_cte_temps(&installed);
                    return Err(EngineError::Unsupported(alloc::format!(
                        "CTE {:?} column list has {} names but body returns {} columns",
                        cte.name,
                        cte.column_overrides.len(),
                        columns.len()
                    )));
                }
                for (col, name) in columns.iter_mut().zip(cte.column_overrides.iter()) {
                    col.name.clone_from(name);
                }
            }
            let schema = spg_storage::TableSchema::new(cte.name.clone(), columns);
            if let Err(e) = self.active_catalog_mut().create_statement_table(schema) {
                self.drop_cte_temps(&installed);
                return Err(EngineError::Storage(e));
            }
            installed.push(cte.name.clone());
            let table = self
                .active_catalog_mut()
                .get_mut(&cte.name)
                .expect("just-created CTE temp must exist");
            if let Some(held) = held {
                held.put_in(table);
            }
            for row in rows {
                if let Err(e) = table.insert(row) {
                    let installed_clone = installed.clone();
                    self.drop_cte_temps(&installed_clone);
                    return Err(EngineError::Storage(e));
                }
            }
        }
        let outcome = body(self);
        // Phase 3 — drop CTE temp tables regardless of outcome.
        self.drop_cte_temps(&installed);
        outcome
    }

    fn drop_cte_temps(&mut self, names: &[String]) {
        for name in names {
            let _ = self.active_catalog_mut().drop_table(name);
        }
    }
}
