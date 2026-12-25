//! Tables and views: creating, dropping and renaming them, and the OID
//! each takes.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;

use crate::{
    Catalog, NonTableKind, OidClass, StorageError, Table, TableSchema, ViewDef, row_header,
};

impl Catalog {
    pub fn create_table(&mut self, mut schema: TableSchema) -> Result<(), StorageError> {
        // a table's column made from a result is read from that column, as after a restart
        (schema.columns.iter_mut()).for_each(|c| c.result_kind = crate::ResultKind::Column);
        self.admit_table(&schema)?;
        self.create_table_in(schema, false)
    }

    /// A table that lives for one statement — a CTE's rows, a catalog
    /// view materialised for a query. It takes a number from the
    /// process's own counter, not the catalog's: the statement is not
    /// replayed as SQL on recovery, so a number taken from the catalog
    /// would move every number handed out after it.
    ///
    /// Keyed inside the session's database, where the name resolves.
    pub fn create_statement_table(&mut self, mut schema: TableSchema) -> Result<(), StorageError> {
        schema.name = self.in_this_database(&schema.name).into_owned();
        self.create_table_in(schema, true)
    }

    fn create_table_in(
        &mut self,
        schema: TableSchema,
        transient: bool,
    ) -> Result<(), StorageError> {
        if self.by_name.contains_key(&schema.name) {
            return Err(StorageError::DuplicateTable {
                name: schema.name.clone(),
            });
        }
        let idx = self.tables.len();
        let name = schema.name.clone();
        let mut t = Table::new(schema);
        // v7.38.18 (S2) — the table inherits the database's collation,
        // which is what its undeclared text columns compare under.
        t.set_db_collation(self.db_collation());
        self.tables.push(Arc::new(t));
        self.by_name.make_mut().insert(name.clone(), idx);
        // v7.39 (round 496) — see `dirty_tables`.
        if !self.dirty_tables.contains(&name) {
            self.dirty_tables.make_mut().insert(name.clone());
        }
        // a RelId never reused, from 1 (0 is unassigned)
        self.next_rel_id += 1;
        let rid = row_header::RelId(self.next_rel_id);
        Arc::make_mut(&mut self.tables[idx]).set_rel_id(rid);
        if transient {
            self.assign_transient_oid(OidClass::Table, &name);
        } else {
            self.assign_relation_oid(OidClass::Table, &name);
        }
        self.number_row_type(&name, transient);
        let serials: alloc::vec::Vec<String> = self.tables[idx]
            .schema
            .columns
            .iter()
            .filter(|c| c.auto_increment)
            .map(|c| c.name.clone())
            .collect();
        for column in serials {
            self.register_serial(&name, &column);
        }
        Ok(())
    }

    /// Remove a table by name; `true` when it existed.
    pub fn drop_table(&mut self, name: &str) -> bool {
        // the session's temporary table first, as a read finds it: `DROP
        // TABLE tmp` leaves a permanent namesake standing
        let key = match self.names().temp_prefix.as_ref() {
            Some(p) => {
                let mangled = alloc::format!("{p}{name}");
                if self.by_name.contains_key(&mangled) {
                    mangled
                } else {
                    name.into()
                }
            }
            None => name.into(),
        };
        // 9.0.0 (C9) — and through the search path, for the same reason:
        // `DROP TABLE t` under `search_path = c9a` drops `c9a.t`, which
        // is the one `SELECT … FROM t` was reading.
        let key = if self.by_name.contains_key(&key) {
            key
        } else {
            match self.resolve_index(&key) {
                Some(idx) => self.tables[idx].schema.name.clone(),
                None => key,
            }
        };
        self.drop_table_by_key(&key)
    }

    /// Drop the table whose catalog key is `key`: no temporary namespace or
    /// search path applies, so a merge that walks keys removes the table it
    /// names and not another the session's path reaches first.
    pub fn drop_table_by_key(&mut self, key: &str) -> bool {
        let dropped = self.remove_table_unchanged(key);
        if dropped {
            // v7.39 (round 496) — see `dirty_tables`. Recorded under the
            // RESOLVED key, which is what a commit-time merge looks up.
            self.dirty_tables.make_mut().insert(key.into());
        }
        dropped
    }

    /// Put `table` under `key`, new or not, and do not record it as changed:
    /// how a transaction's copy takes what another session committed. A
    /// table recorded is the transaction's own at its COMMIT, which would
    /// undo what others do to it until then.
    pub fn put_table_unchanged(&mut self, key: &str, table: Arc<Table>) {
        if let Some(&idx) = self.by_name.get(key) {
            self.tables[idx] = table;
            return;
        }
        self.by_name
            .make_mut()
            .insert(key.into(), self.tables.len());
        self.tables.push(table);
    }

    /// [`Self::drop_table_by_key`] for a table another session dropped: it is
    /// not recorded as changed, as in [`Self::put_table_unchanged`].
    pub fn remove_table_unchanged(&mut self, key: &str) -> bool {
        let key = String::from(key);
        let Some(idx) = self.by_name.make_mut().remove(&key) else {
            return false;
        };
        if let Some(table_oid) = self.oid_of(OidClass::Table, &key) {
            self.forget_table_children(table_oid);
        }
        self.forget_oid(OidClass::Table, &key);
        self.forget_row_type(&key);
        self.drop_statistics_on(&key, None);
        self.forget_published_table(&key);
        // its triggers and rules go with it, or a table made later under the
        // same name inherits them
        if self.triggers.iter().any(|t| t.table == key) {
            self.triggers.make_mut().retain(|t| t.table != key);
        }
        if self.rules.iter().any(|r| r.table == key) {
            self.rules.make_mut().retain(|r| r.table != key);
        }
        // swap_remove invalidates the trailing index → rebuild
        // by_name for affected entries.
        self.tables.swap_remove(idx);
        // Re-stamp moved table's index slot in by_name.
        if idx < self.tables.len() {
            let moved_name = self.tables[idx].schema.name.clone();
            self.by_name.make_mut().insert(moved_name, idx);
        }
        true
    }

    /// Rename a table, with every reference to it: its OIDs, the foreign
    /// keys of other tables that point at it, the triggers that watch it.
    ///
    /// # Errors
    /// `TableNotFound` for an old name not there, `DuplicateTable` for a
    /// new name taken.
    pub fn rename_table(&mut self, old: &str, new: &str) -> Result<(), StorageError> {
        if old == new {
            return Ok(());
        }
        if self.by_name.contains_key(new) {
            return Err(StorageError::Corrupt(format!(
                "rename_table: target name \"{new}\" already exists"
            )));
        }
        self.relation_name_free(new, false)?;
        let idx = self
            .by_name
            .make_mut()
            .remove(old)
            .ok_or_else(|| StorageError::TableNotFound { name: old.into() })?;
        Arc::make_mut(&mut self.tables[idx]).schema_mut().name = new.to_string();
        self.by_name.make_mut().insert(new.to_string(), idx);
        self.move_oid(OidClass::Table, old, new);
        self.move_row_type(old, new);
        self.retarget_signatures(old, new);
        for t in self.tables.iter_mut().map(Arc::make_mut) {
            for fk in &mut t.schema_mut().foreign_keys {
                if fk.parent_table == old {
                    fk.parent_table = new.to_string();
                }
            }
        }
        self.rename_relation_refs(old, new);
        self.retarget_type_uses(old, new);
        Ok(())
    }

    /// v7.17.0 Phase 1.2 — install a VIEW, replacing one of the name when
    /// `or_replace`, or doing nothing then when `if_not_exists`.
    pub fn create_view(
        &mut self,
        def: ViewDef,
        or_replace: bool,
        if_not_exists: bool,
    ) -> Result<(), StorageError> {
        if self.views.contains_key(&def.name) {
            if or_replace {
                self.mark_nontable_dirty(NonTableKind::View, &def.name);
                self.views.make_mut().insert(def.name.clone(), def);
                return Ok(());
            }
            if if_not_exists {
                return Ok(());
            }
        }
        // a view, table and sequence share one namespace (42P07)
        let taken = |n| self.by_name.contains_key(n) || self.sequences.contains_key(n);
        if self.views.contains_key(&def.name) || taken(&def.name) {
            return Err(StorageError::DuplicateTable {
                name: def.name.clone(),
            });
        }
        self.relation_name_free(&def.name, true)?;
        self.assign_relation_oid(OidClass::View, &def.name);
        self.number_row_type(&def.name, false);
        self.views.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    /// `ALTER VIEW old RENAME TO new`. The owner entry moves with it:
    /// `object_owners` is keyed by name, and one left behind would go to
    /// the next view of the old name.
    pub fn rename_view(&mut self, old: &str, new: &str) -> Result<(), StorageError> {
        if !self.views.contains_key(old) {
            return Err(StorageError::TableNotFound {
                name: String::from(old),
            });
        }
        if self.relation_name_taken(new) {
            return Err(StorageError::DuplicateTable {
                name: String::from(new),
            });
        }
        self.relation_name_free(new, false)?;
        self.mark_nontable_dirty(NonTableKind::View, old);
        self.mark_nontable_dirty(NonTableKind::View, new);
        if let Some(mut def) = self.views.make_mut().remove(old) {
            def.name = String::from(new);
            self.views.make_mut().insert(String::from(new), def);
        }
        self.move_object_owner(NonTableKind::View, old, new);
        self.move_oid(OidClass::View, old, new);
        self.move_row_type(old, new);
        self.retarget_signatures(old, new);
        self.retarget_type_uses(old, new);
        Ok(())
    }

    /// Remove a view and its ACLs by name; true when there was one.
    pub fn drop_view(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::View, name);
        let gone = self.views.make_mut().remove(name).is_some();
        if gone {
            if let Some(oid) = self.oid_of(OidClass::View, name) {
                self.set_object_acl(b'v', oid, None);
                self.forget_view_column_acls(oid);
                self.set_view_options(oid, alloc::vec::Vec::new());
                self.forget_view_defaults(oid);
            }
            self.forget_oid(OidClass::View, name);
            self.forget_row_type(name);
        }
        gone
    }

    /// Column `col_pos` of `parent` is gone: every foreign key that reads
    /// `parent`, its own included, reads the later columns one lower.
    pub fn shift_fk_parent_columns(&mut self, parent: &str, col_pos: usize) {
        let referencing: alloc::vec::Vec<String> = self
            .iter_tables()
            .filter(|t| {
                t.schema()
                    .foreign_keys
                    .iter()
                    .any(|fk| fk.parent_table == parent)
            })
            .map(|t| t.schema().name.clone())
            .collect();
        for key in referencing {
            let Some(t) = self.get_by_key_mut(&key) else {
                continue;
            };
            for fk in &mut t.schema_mut().foreign_keys {
                if fk.parent_table == parent {
                    for c in &mut fk.parent_columns {
                        if *c > col_pos {
                            *c -= 1;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use alloc::vec;

    use crate::{Catalog, ColumnSchema, DataType, TableSchema};

    fn with_table() -> Catalog {
        let mut c = Catalog::new();
        let columns = vec![ColumnSchema::new("i", DataType::Int, true)];
        c.create_table(TableSchema::new("t", columns)).unwrap();
        c.clear_dirty_tables();
        c
    }

    #[test]
    fn a_table_put_or_removed_unchanged_is_not_recorded() {
        let from = with_table();
        let table = from.table_arc_by_key("t").unwrap();
        let mut c = Catalog::new();
        c.put_table_unchanged("t", Arc::clone(&table));
        assert!(Arc::ptr_eq(&c.table_arc_by_key("t").unwrap(), &table));
        c.put_table_unchanged("t", table);
        assert_eq!(c.table_names(), ["t"]);
        assert!(c.dirty_tables().is_empty());
        assert!(c.remove_table_unchanged("t"));
        assert!(!c.remove_table_unchanged("t"));
        assert_eq!(c.table_names(), [] as [&str; 0]);
        assert!(c.dirty_tables().is_empty());
    }

    #[test]
    fn a_table_installed_or_dropped_is_recorded() {
        let from = with_table();
        let mut c = Catalog::new();
        c.install_table("t", from.get_by_key("t").unwrap().clone());
        assert!(c.dirty_tables().contains("t"));
        c.clear_dirty_tables();
        assert!(!c.drop_table_by_key("u"));
        assert!(c.dirty_tables().is_empty());
        assert!(c.drop_table_by_key("t"));
        assert!(c.dirty_tables().contains("t"));
    }
}
