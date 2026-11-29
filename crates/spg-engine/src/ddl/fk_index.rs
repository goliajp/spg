//! MySQL gives a foreign key an index of its own when no index of the table
//! begins with the key's columns, in their order (MySQL 9.7: `FOREIGN KEY
//! (a)` on a table with no key on `a` adds `KEY a (a)`). The index is named
//! by `FOREIGN KEY name (…)`, else by the constraint's name, else as MySQL
//! names any key, and it stays when the foreign key is dropped.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::ForeignKeyConstraint;

use crate::{Engine, EngineError};

impl Engine {
    /// Builds the index foreign key `fk` of table `tbl` needs, in a MySQL session.
    pub(super) fn ensure_mysql_fk_index(
        &mut self,
        tbl: &str,
        fk: &ForeignKeyConstraint,
    ) -> Result<(), EngineError> {
        if !self.sess().speaks_mysql {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(t) = cat.get(tbl) else {
            return Ok(());
        };
        let key = t.schema().name.clone();
        let declared: Vec<String> = (fk.columns.iter())
            .filter_map(|c| {
                t.schema()
                    .columns
                    .iter()
                    .find(|d| d.name.eq_ignore_ascii_case(c))
            })
            .map(|d| d.name.clone())
            .collect();
        let positions: Vec<usize> = (declared.iter())
            .filter_map(|c| t.schema().columns.iter().position(|d| d.name == *c))
            .collect();
        // a key's columns, or an index's leading columns that are plain columns
        let by_key =
            (t.schema().uniqueness_constraints.iter()).any(|u| u.columns.starts_with(&positions));
        let by_index = t.indices().iter().any(|i| {
            let parts: Vec<usize> = core::iter::once(i.column_position)
                .chain(i.extra_column_positions.iter().copied())
                .collect();
            let plain = |k: usize| match k {
                0 => i.expression.is_none(),
                _ => i.extra_expressions.get(k - 1).is_none_or(Option::is_none),
            };
            parts.starts_with(&positions) && (0..positions.len()).all(plain)
        });
        let covered = by_key || by_index;
        if covered || positions.len() != fk.columns.len() {
            return Ok(());
        }
        let name = match fk.index_name.clone().or_else(|| fk.name.clone()) {
            Some(n) => n,
            None => super::key_names::choose_key_name(t, &key, &declared, true),
        };
        self.add_mysql_key(&key, (&Some(name), &declared, &[], &[]), false)
    }
}
