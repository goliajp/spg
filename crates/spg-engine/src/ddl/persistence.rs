//! A table's persistence: `SET LOGGED` / `SET UNLOGGED`, and the foreign
//! keys between permanent and unlogged tables PostgreSQL refuses. The
//! sequences a table owns follow it.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::relname;

use crate::{Engine, EngineError};

/// `message` with the schema, table and constraint it concerns.
fn concerning(mut message: String, schema: &str, table: &str, constraint: Option<&str>) -> String {
    use crate::error_fields::write_named;
    write_named(&mut message, b's', schema);
    write_named(&mut message, b't', table);
    if let Some(c) = constraint {
        write_named(&mut message, b'n', c);
    }
    message
}

fn permanent_only() -> EngineError {
    raised(
        "42P16",
        String::from("constraints on permanent tables may reference only permanent tables"),
    )
}

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

impl Engine {
    fn table_unlogged(&self, key: &str) -> bool {
        self.active_catalog()
            .get(key)
            .is_some_and(|t| t.schema().unlogged)
    }

    /// A permanent table `name` being made may reference only permanent
    /// tables, checked before its keys are resolved, as PostgreSQL does.
    pub(super) fn check_new_references(
        &self,
        unlogged: bool,
        name: &str,
        keys: &[spg_sql::ast::ForeignKeyConstraint],
    ) -> Result<(), EngineError> {
        if unlogged {
            return Ok(());
        }
        for fk in keys {
            let parent = self.table_key(&fk.parent_table);
            if parent
                .as_deref()
                .is_some_and(|p| p != name && self.table_unlogged(p))
            {
                return Err(permanent_only());
            }
        }
        Ok(())
    }

    /// `ALTER TABLE tbl ADD FOREIGN KEY … REFERENCES parent`.
    pub(super) fn check_added_reference(&self, tbl: &str, parent: &str) -> Result<(), EngineError> {
        let parent = self
            .table_key(parent)
            .unwrap_or_else(|| String::from(parent));
        match self.active_catalog().get(tbl) {
            Some(t)
                if !t.schema().unlogged
                    && t.schema().name != parent
                    && self.table_unlogged(&parent) =>
            {
                Err(permanent_only())
            }
            _ => Ok(()),
        }
    }

    /// `ALTER TABLE tbl SET LOGGED` (`logged`) or `SET UNLOGGED`.
    pub(super) fn alter_set_logged(&mut self, tbl: &str, logged: bool) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let t = cat.get(tbl).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound { name: tbl.into() })
        })?;
        let key = t.schema().name.clone();
        let shown = String::from(cat.listed_name(&key).unwrap_or(relname(&key)));
        let schema = match Self::temp_session_of(spg_sql::namespace::bare_of(&key)) {
            Some(sid) => alloc::format!("pg_temp_{sid}"),
            None => String::from(cat.listed_schema(&key)),
        };
        let word = if logged { "logged" } else { "unlogged" };
        if spg_sql::namespace::bare_of(&key).starts_with(spg_storage::Catalog::TEMP_NAME_MARKER) {
            let msg = alloc::format!(
                "cannot change logged status of table \"{shown}\" because it is temporary"
            );
            return Err(raised("42P16", concerning(msg, &schema, &shown, None)));
        }
        if t.schema().partitioned_as().is_some() {
            return Err(EngineError::Hinted {
                hint: String::from(
                    "DETAIL:  This operation is not supported for partitioned tables.",
                ),
                inner: Box::new(raised(
                    "42809",
                    alloc::format!(
                        "ALTER action SET {} cannot be performed on relation \"{shown}\"",
                        word.to_ascii_uppercase()
                    ),
                )),
            });
        }
        if t.schema().unlogged != logged {
            return Ok(());
        }
        let refused = |other: &str, constraint: String| {
            let msg = alloc::format!(
                "could not change table \"{shown}\" to {word} because it references {} table \
                 \"{}\"",
                if logged { "unlogged" } else { "logged" },
                relname(other)
            );
            raised("42P16", concerning(msg, &schema, &shown, Some(&constraint)))
        };
        if logged {
            // the tables it references must be permanent
            for fk in &t.schema().foreign_keys {
                if fk.parent_table != key && self.table_unlogged(&fk.parent_table) {
                    let name = crate::system_catalog::pg_fk_conname(t, fk, &key);
                    return Err(refused(&fk.parent_table, name));
                }
            }
        } else {
            // no permanent table may reference it
            for other in cat.iter_tables() {
                let s = other.schema();
                if s.name == key || s.unlogged {
                    continue;
                }
                if let Some(fk) = s.foreign_keys.iter().find(|fk| fk.parent_table == key) {
                    let name = crate::system_catalog::pg_fk_conname(other, fk, &s.name);
                    return Err(refused(&s.name, name));
                }
            }
            if self
                .publications()
                .iter()
                .any(|p| p.tables.iter().any(|m| m.table == key))
            {
                return Err(EngineError::Hinted {
                    hint: String::from("DETAIL:  Unlogged relations cannot be replicated."),
                    inner: Box::new(raised(
                        "55000",
                        alloc::format!(
                            "cannot change table \"{shown}\" to unlogged because it is part of a \
                             publication"
                        ),
                    )),
                });
            }
        }
        let owned: Vec<String> = cat
            .sequences_all()
            .iter()
            .filter(|(_, d)| d.owned_by.as_ref().is_some_and(|(t, _)| *t == key))
            .map(|(k, _)| k.clone())
            .collect();
        let cat = self.active_catalog_mut();
        if let Some(t) = cat.get_mut(&key) {
            t.schema_mut().unlogged = !logged;
        }
        for seq in owned {
            if let Some(d) = cat.sequence_mut(&seq) {
                d.unlogged = !logged;
            }
        }
        Ok(())
    }
}
