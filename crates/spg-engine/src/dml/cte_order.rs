//! When a data-modifying WITH query runs: before the statement when the
//! statement reads it, through another WITH query or itself, and after it
//! otherwise, as PostgreSQL runs one nothing reads once the statement is
//! done. A VOLATILE function the statement calls sees which.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody};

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
}
