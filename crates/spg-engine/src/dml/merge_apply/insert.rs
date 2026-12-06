//! INSERT actions share ordinary INSERT's defaults and BEFORE triggers.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::Value;

use super::super::merge_returning::{MergeRetRecord, stored_and_where};
use super::super::{merge_hierarchy, returning};
use super::{Applied, MergeAct, MergeTarget, missing};
use crate::merge_after::MergeFired;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// The INSERT actions, through the INSERT executor: their omitted columns
    /// take defaults (a `serial`'s next id, a STORED generated column), and
    /// the end-of-statement checks and AFTER triggers belong to the MERGE.
    pub(super) fn merge_inserts(
        &mut self,
        t: &MergeTarget<'_>,
        seg: &mut [MergeAct],
        ret: &mut [MergeRetRecord],
        st: &mut Applied,
    ) -> Result<(), EngineError> {
        for act in seg.iter_mut() {
            let MergeAct::Insert {
                written,
                vals,
                ret: slot,
                overriding,
            } = act
            else {
                continue;
            };
            let columns: Vec<String> = (written.iter())
                .filter_map(|&p| t.cols.get(p).map(|c| c.name.clone()))
                .collect();
            let typed = |p: usize| merge_hierarchy::literal(vals[p].clone(), t.cols.get(p));
            let row: Vec<Expr> = written
                .iter()
                .map(|&p| typed(p))
                .collect::<Result<_, _>>()?;
            let insert = spg_sql::ast::InsertStatement {
                ctes: Vec::new(),
                table: String::from(t.name),
                table_qualified: false,
                alias: None,
                columns: (!columns.is_empty()).then_some(columns),
                rows: alloc::vec![row],
                select_source: None,
                on_conflict: None,
                // Its RETURNING is the row as stored, for MERGE's own
                // RETURNING and AFTER triggers, and where it was written.
                returning: (slot.is_some() || st.after_insert || st.collect_inserted_keys)
                    .then(stored_and_where),
                overriding: *overriding,
                mysql_ignore: false,
            };
            let done = self.exec_insert_inner(insert, st.insert_scope);
            // a BEFORE INSERT trigger may have dropped the row
            let wrote = match done? {
                QueryResult::CommandOk { affected: n, .. } => n > 0,
                QueryResult::Rows { rows, .. } => match rows.first().map(|r| r.values.as_slice()) {
                    Some([stored @ .., Value::Tid(_, off), Value::Xid(xmin), oid]) => {
                        let version = returning::Version::from_cells(*off, *xmin);
                        if st.collect_inserted_keys {
                            st.inserted.push(version);
                        }
                        if st.after_insert {
                            st.fired.push(MergeFired::Insert(stored.to_vec()));
                        }
                        // MERGE … RETURNING shows the row as stored
                        if let Some(r) = slot.map(|s| &mut ret[s]) {
                            r.target_final = stored.to_vec();
                            r.new = Some(stored.to_vec());
                            r.new_version = Some(version);
                            // the partition it was routed to
                            r.table_oid = match oid {
                                Value::BigInt(o) => Some(*o),
                                Value::Int(o) => Some(i64::from(*o)),
                                _ => None,
                            };
                        }
                        true
                    }
                    _ => false,
                },
            };
            st.stats.inserted += usize::from(wrote);
        }
        Ok(())
    }

    pub(super) fn merge_inserted_keys(
        &mut self,
        name: &str,
        inserted: &[returning::Version],
    ) -> Result<(), EngineError> {
        if inserted.is_empty() {
            return Ok(());
        }
        let table = self
            .active_catalog()
            .get(name)
            .ok_or_else(|| missing(name))?;
        let live = self.check_snapshot();
        let values: Vec<_> = inserted
            .iter()
            .filter_map(|version| version.live_row(table, &live))
            .map(|row| row.values.clone())
            .collect();
        self.inserted_keys_hold(name, table.schema().foreign_keys.clone(), &values)
    }
}
