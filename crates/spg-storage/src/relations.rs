//! Tables and views: creating, dropping and renaming them, and the OID
//! each takes.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;

use crate::{
    Catalog, NonTableKind, OidClass, StorageError, Table, TableSchema, ViewDef, row_header,
};

impl Catalog {
    pub fn create_table(&mut self, schema: TableSchema) -> Result<(), StorageError> {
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
        // v7.37.15 (Phase C.1) — stamp the new relation with a stable,
        // monotonic, never-reused RelId. Pre-increment so ids start at
        // 1 (0 = UNASSIGNED); a later DROP TABLE frees the slot but not
        // the id.
        self.next_rel_id += 1;
        let rid = row_header::RelId(self.next_rel_id);
        Arc::make_mut(&mut self.tables[idx]).set_rel_id(rid);
        if transient {
            self.assign_transient_oid(OidClass::Table, &name);
        } else {
            self.assign_relation_oid(OidClass::Table, &name);
        }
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
        // v7.39 (round 436) — resolve through the session's temp namespace
        // first, exactly as a read would: MariaDB's plain `DROP TABLE tmp`
        // drops the TEMPORARY one and leaves a permanent namesake standing
        // (measured). Removing by the raw name would have dropped the
        // permanent table out from under every other session.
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
        let key = String::from(key);
        let Some(idx) = self.by_name.make_mut().remove(&key) else {
            return false;
        };
        // v7.39 (round 496) — see `dirty_tables`. Recorded under the
        // RESOLVED key, which is what a commit-time merge looks up.
        self.dirty_tables.make_mut().insert(key.clone());
        if let Some(table_oid) = self.oid_of(OidClass::Table, &key) {
            self.forget_table_children(table_oid);
        }
        self.forget_oid(OidClass::Table, &key);
        self.drop_statistics_on(&key, None);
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

    /// v7.16.2 — rename a table (mailrs round-10 A.5). Updates
    /// the schema name, the catalog name → index map, and
    /// rewrites every reference dangling at the table name:
    ///   * every FK on every OTHER table whose `parent_table`
    ///     pointed at the old name now points at the new
    ///     name, so FK enforcement keeps working
    ///   * every trigger watching the table updates its `table`
    ///     field
    /// Returns `Ok` on success; `Err(StorageError::TableNotFound)`
    /// when the old name isn't in the catalog and
    /// `Err(StorageError::DuplicateTable)` when the new name is
    /// already taken.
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
        for t in self.tables.iter_mut().map(Arc::make_mut) {
            for fk in &mut t.schema_mut().foreign_keys {
                if fk.parent_table == old {
                    fk.parent_table = new.to_string();
                }
            }
        }
        self.rename_relation_refs(old, new);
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
            // v7.39 (read01 round 47) — a view is a relation to PG (42P07).
            return Err(StorageError::Corrupt(format!(
                "relation \"{}\" already exists",
                def.name
            )));
        }
        // Reject name collision with tables / sequences — same
        // namespace per PG.
        if self.by_name.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "view {:?} would shadow an existing table",
                def.name
            )));
        }
        if self.sequences.contains_key(&def.name) {
            return Err(StorageError::Corrupt(format!(
                "view {:?} would shadow an existing sequence",
                def.name
            )));
        }
        self.relation_name_free(&def.name, true)?;
        self.assign_relation_oid(OidClass::View, &def.name);
        self.views.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    /// 9.0.0 — `ALTER VIEW old RENAME TO new`. It was a silent no-op:
    /// the parser's consume-to-boundary tail reported success and the
    /// view kept its name, so a migration that renamed a view left the
    /// old one in place and the new one nowhere.
    ///
    /// The owner entry moves with it — `object_owners` is keyed by name,
    /// so leaving it behind would hand the renamed view the default
    /// owner and hand the NEXT view of the old name this one's.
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
        Ok(())
    }

    /// Remove a view, and its ACL, by name; true when there was one.
    pub fn drop_view(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::View, name);
        let gone = self.views.make_mut().remove(name).is_some();
        if gone {
            if let Some(oid) = self.oid_of(OidClass::View, name) {
                self.set_object_acl(b'v', oid, None);
                self.set_view_options(oid, alloc::vec::Vec::new());
            }
            self.forget_oid(OidClass::View, name);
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
