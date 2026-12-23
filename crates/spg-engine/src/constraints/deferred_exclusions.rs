//! A DEFERRABLE exclusion constraint, checked at COMMIT (or at `SET
//! CONSTRAINTS … IMMEDIATE`) when it is deferred: over the rows the
//! transaction wrote, against every other live row and among themselves.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::ExclusionConstraint;

use crate::EngineError;

/// Whether `ex` waits for COMMIT in the transaction `st`: a `SET
/// CONSTRAINTS` naming it, else one for all, else its declared timing.
fn deferred_in(st: &crate::TxState, ex: &ExclusionConstraint) -> bool {
    ex.deferrable
        && st
            .constraints_deferred_by_name
            .get(&ex.name)
            .copied()
            .unwrap_or_else(|| st.constraints_deferred.unwrap_or(ex.initially_deferred))
}

impl crate::Engine {
    /// Whether the exclusion constraint `name` is deferrable; `None` when no
    /// table has one by that name.
    pub(crate) fn exclusion_named(&self, name: &str) -> Option<bool> {
        let cat = self.active_catalog();
        cat.table_names().into_iter().find_map(|t| {
            let t = cat.get(&t)?;
            let ex = t
                .schema()
                .exclusion_constraints
                .iter()
                .find(|ex| ex.name == name)?;
            Some(ex.deferrable)
        })
    }

    /// `all`, without the constraints the current transaction defers.
    pub(crate) fn exclusions_checked_now(
        &self,
        all: &[ExclusionConstraint],
    ) -> Vec<ExclusionConstraint> {
        let st = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx));
        (all.iter())
            .filter(|ex| st.is_none_or(|st| !deferred_in(st, ex)))
            .cloned()
            .collect()
    }
}

/// The deferred exclusion constraints of `tables` (those `only` names, when
/// given), over the live rows whose version is one of `own`.
pub(crate) fn check(
    cat: &spg_storage::Catalog,
    st: &crate::TxState,
    tables: &[String],
    own: &[u64],
    only: Option<&[String]>,
    live: &spg_storage::snapshot::Snapshot,
) -> Result<(), EngineError> {
    for tname in tables {
        let Some(t) = cat.get_by_key(tname) else {
            continue;
        };
        let deferred: Vec<ExclusionConstraint> = (t.schema().exclusion_constraints.iter())
            .filter(|ex| only.is_none_or(|names| names.iter().any(|n| *n == ex.name)))
            .filter(|ex| deferred_in(st, ex))
            .cloned()
            .collect();
        if deferred.is_empty() {
            continue;
        }
        let headers = t.headers();
        let written: Vec<(usize, Vec<spg_storage::Value<'static>>)> = (t.rows().iter())
            .enumerate()
            .filter(|(i, _)| {
                t.is_row_visible(*i, live) && headers.get(*i).is_some_and(|h| own.contains(&h.xmin))
            })
            .map(|(i, r)| (i, r.values.clone()))
            .collect();
        super::enforce_exclusion_updates(cat, tname, &deferred, &written, live)?;
    }
    Ok(())
}
