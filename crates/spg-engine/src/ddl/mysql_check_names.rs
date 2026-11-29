//! MySQL names a CHECK constraint that was given none when it is made:
//! `<table>_chk_<n>`, numbered in the order the table declares them and
//! past the highest such number it already has (MySQL 9.7: a table's
//! three unnamed checks are `z_chk_1` to `z_chk_3`, and one ALTER TABLE
//! adds later is `z_chk_4`).

use crate::Engine;

impl Engine {
    /// Names each unnamed CHECK of the table stored under `key`.
    pub(crate) fn name_mysql_checks(&mut self, key: &str) {
        let unnamed = (self.active_catalog().get_by_key(key))
            .is_some_and(|t| t.schema().checks.iter().any(|c| c.name.is_none()));
        // a table with none to name is left unwritten
        let Some(t) = self
            .active_catalog_mut()
            .get_by_key_mut(key)
            .filter(|_| unnamed)
        else {
            return;
        };
        let prefix = alloc::format!("{}_chk_", spg_sql::namespace::relname(key));
        let checks = &mut t.schema_mut().checks;
        let numbered = |n: &str| n.strip_prefix(prefix.as_str())?.parse::<u32>().ok();
        let mut last = (checks.iter().filter_map(|c| numbered(c.name.as_deref()?)))
            .max()
            .unwrap_or(0);
        for c in checks.iter_mut().filter(|c| c.name.is_none()) {
            last += 1;
            c.name = Some(alloc::format!("{prefix}{last}"));
        }
    }
}
