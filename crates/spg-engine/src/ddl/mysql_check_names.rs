//! MySQL names a CHECK constraint or a foreign key that was given none when
//! it is made: `<table>_chk_<n>` and `<table>_ibfk_<n>`, numbered in the
//! order the table declares them and past the highest such number it
//! already has (MySQL 9.7: a table's three unnamed checks are `z_chk_1` to
//! `z_chk_3`, and one ALTER TABLE adds later is `z_chk_4`).

use alloc::string::String;

use crate::Engine;

/// Names each `None` in `names` `<prefix><n>`, past the highest `n` taken.
fn number<'a>(prefix: &str, names: impl Iterator<Item = &'a mut Option<String>>) {
    let mut names: alloc::vec::Vec<&mut Option<String>> = names.collect();
    let numbered = |n: &str| n.strip_prefix(prefix)?.parse::<u32>().ok();
    let mut last = (names.iter().filter_map(|n| numbered(n.as_deref()?)))
        .max()
        .unwrap_or(0);
    for n in names.iter_mut().filter(|n| n.is_none()) {
        last += 1;
        **n = Some(alloc::format!("{prefix}{last}"));
    }
}

impl Engine {
    /// Names each unnamed CHECK and foreign key of the table stored under `key`.
    pub(crate) fn name_mysql_checks(&mut self, key: &str) {
        let unnamed = (self.active_catalog().get_by_key(key)).is_some_and(|t| {
            t.schema().checks.iter().any(|c| c.name.is_none())
                || t.schema().foreign_keys.iter().any(|f| f.name.is_none())
        });
        // a table with none to name is left unwritten
        let Some(t) = self
            .active_catalog_mut()
            .get_by_key_mut(key)
            .filter(|_| unnamed)
        else {
            return;
        };
        let table = spg_sql::namespace::relname(key);
        let schema = t.schema_mut();
        number(
            &alloc::format!("{table}_chk_"),
            schema.checks.iter_mut().map(|c| &mut c.name),
        );
        number(
            &alloc::format!("{table}_ibfk_"),
            schema.foreign_keys.iter_mut().map(|f| &mut f.name),
        );
    }
}
