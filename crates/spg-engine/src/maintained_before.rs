//! What an ANALYZE or VACUUM (ANALYZE) of a list had done when a later
//! relation's column list failed it. Outside a transaction block
//! PostgreSQL 18.6 does each relation in a transaction of its own, so
//! those before the failure stay done; the failed statement itself rolls
//! back here, and its host runs this one in its place.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, Statement};

use crate::Engine;

impl Engine {
    /// The statement maintaining the relations `stmt` names before the
    /// first whose column list is refused; `None` when there are none, or
    /// when a name is missing, which fails the statement before any work.
    #[must_use]
    pub fn maintained_before_failure(&self, stmt: &Statement) -> Option<String> {
        match stmt {
            Statement::Analyze(list) => {
                Some(Statement::Analyze(self.before_failure(list)?).to_string())
            }
            Statement::Vacuum {
                tables,
                full,
                analyze: true,
            } => {
                let vacuum = Statement::Vacuum {
                    tables: self.before_failure(tables)?,
                    full: *full,
                    analyze: true,
                };
                Some(vacuum.to_string())
            }
            _ => None,
        }
    }

    fn before_failure(&self, list: &[MaintainedRelation]) -> Option<Vec<MaintainedRelation>> {
        if self.sess().speaks_mysql {
            return None;
        }
        let cat = self.active_catalog();
        let mut before = Vec::new();
        let mut failed = false;
        for r in list {
            // answered with a warning, which the failed statement gave
            if self.system_relation(&r.name).is_some() {
                continue;
            }
            let key = cat.get(&r.name)?.schema().name.clone();
            let keys = crate::rel_estimates::partitions_first(cat, key);
            let held = |k: &String| self.acl_holds(k, spg_storage::priv_bits::MAINTAIN);
            if failed || !keys.iter().all(held) {
                continue;
            }
            failed = (keys.iter()).any(|k| self.check_analyzed_columns(k, &r.columns).is_err());
            if !failed {
                before.push(r.clone());
            }
        }
        (failed && !before.is_empty()).then_some(before)
    }
}
