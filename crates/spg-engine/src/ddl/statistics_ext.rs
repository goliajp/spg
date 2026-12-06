//! `CREATE STATISTICS`, `DROP STATISTICS` and the `ALTER STATISTICS` forms.
//! An object lives in a schema; an unnamed one is named after its table and
//! columns and goes in the table's schema, as on PostgreSQL.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterObjectKind, Statement};
use spg_sql::namespace::{SEP, bare_of, qualified_key, schema_of};
use spg_storage::StatisticsExtDef;

use super::conversions::written;
use super::owner_checks::written as shown;
use crate::{Engine, EngineError, QueryResult};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

fn missing(name: &str) -> String {
    format!("statistics object \"{}\" does not exist", shown(name))
}

/// `stored` with its last name part replaced by `bare`.
fn sibling_key(stored: &str, bare: &str) -> String {
    match stored.rfind(SEP) {
        Some(i) => format!("{}{bare}", &stored[..=i]),
        None => String::from(bare),
    }
}

/// The kinds as PostgreSQL stores them, in its order; none is all three.
fn kind_letters(kinds: &[String]) -> Result<Vec<String>, EngineError> {
    let mut letters = Vec::new();
    for k in kinds {
        letters.push(match k.as_str() {
            "ndistinct" => "d",
            "dependencies" => "f",
            "mcv" => "m",
            other => return Err(refused(format!("unrecognized statistics kind \"{other}\""))),
        });
    }
    if letters.is_empty() {
        letters = alloc::vec!["d", "f", "m"];
    }
    letters.sort_unstable();
    letters.dedup();
    Ok(letters.into_iter().map(String::from).collect())
}

impl Engine {
    pub(crate) fn exec_statistics_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::CreateStatistics {
                name,
                if_not_exists,
                kinds,
                columns,
                table,
            } => {
                self.exec_create_statistics(name.as_deref(), *if_not_exists, kinds, columns, table)?
            }
            Statement::DropObjects {
                kind: AlterObjectKind::Statistics,
                names,
                if_exists,
                ..
            } => self.exec_drop_statistics(names, *if_exists)?,
            Statement::AlterObjectSetSchema {
                kind: AlterObjectKind::Statistics,
                name,
                schema,
                ..
            } => self.set_statistics_schema(name, schema)?,
            Statement::AlterStatisticsTarget {
                name,
                if_exists,
                target,
            } => self.set_statistics_target(name, *if_exists, *target)?,
            other => return Err(refused(format!("cannot perform {other}"))),
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// The object `name` names: in its written schema, else the first on
    /// the search path holding one. `Err` names a written schema that does
    /// not exist.
    pub(crate) fn find_statistics(&self, name: &str) -> Result<Option<String>, EngineError> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        if let Some(schema) = schema {
            if !cat.schema_exists(schema) {
                return Err(crate::schema_acl::schema_missing(schema));
            }
            let key = self.qualified_creation_key(&qualified_key(schema, bare));
            return Ok(cat.statistics_ext_def(&key).is_some().then_some(key));
        }
        Ok(cat
            .effective_search_path()
            .iter()
            .filter(|s| cat.schema_exists(s))
            .map(|s| self.qualified_creation_key(&qualified_key(s, bare)))
            .find(|k| cat.statistics_ext_def(k).is_some()))
    }

    fn statistics_named(&self, name: &str) -> Result<String, EngineError> {
        self.find_statistics(name)?
            .ok_or_else(|| refused(missing(name)))
    }

    /// Refuse unless the current role may act as the object's owner.
    pub(crate) fn require_statistics_owner(
        &self,
        key: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let owner = cat
            .statistics_ext_def(key)
            .and_then(|d| crate::system_catalog::pg_statistic_ext::statistics_owner(cat, d));
        self.require_owner(owner, || format!("statistics object {}", shown(name)))
    }

    /// [`Self::require_alter_owner`] for an object: its schema, or `None`
    /// when there is none.
    pub(crate) fn require_statistics_alter(
        &self,
        name: &str,
    ) -> Result<Option<String>, EngineError> {
        let Ok(Some(key)) = self.find_statistics(name) else {
            return Ok(None);
        };
        self.require_statistics_owner(&key, name)?;
        Ok(Some(String::from(schema_of(&key))))
    }

    fn exec_create_statistics(
        &mut self,
        name: Option<&str>,
        if_not_exists: bool,
        kinds: &[String],
        columns: &[String],
        table: &str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get(table) else {
            if cat.view(table).is_some() {
                return Err(refused(format!(
                    "cannot define statistics for relation \"{}\"\nDETAIL:  This operation is not supported for views.",
                    bare_of(table)
                )));
            }
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound {
                    name: String::from(table),
                },
            ));
        };
        let table_key = t.schema().name.clone();
        let owner = String::from(self.table_owner(t.schema()));
        self.require_owner(Some(&owner), || format!("table {}", bare_of(&table_key)))?;
        let key = match name.map(written) {
            Some((Some(schema), bare)) => {
                if !cat.schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                Some(self.qualified_creation_key(&qualified_key(schema, bare)))
            }
            Some((None, bare)) => Some(self.creation_key(bare, false)?),
            None => None,
        };
        if let Some(key) = key.as_deref()
            && cat.statistics_ext_def(key).is_some()
        {
            let taken = format!("statistics object \"{}\" already exists", bare_of(key));
            if !if_not_exists {
                return Err(refused(taken));
            }
            self.notice(format!("{taken}, skipping"));
            return Ok(());
        }
        for c in columns {
            if !t.schema().columns.iter().any(|x| x.name == *c) {
                return Err(refused(format!("column \"{c}\" does not exist")));
            }
        }
        if columns.len() < 2 {
            return Err(refused(String::from(
                "extended statistics require at least 2 columns",
            )));
        }
        if columns.len() > 8 {
            return Err(refused(String::from(
                "cannot have more than 8 columns in statistics",
            )));
        }
        if (1..columns.len()).any(|i| columns[..i].contains(&columns[i])) {
            return Err(refused(String::from(
                "duplicate column name in statistics definition",
            )));
        }
        let kinds = kind_letters(kinds)?;
        let def = StatisticsExtDef {
            name: key.unwrap_or_else(|| self.unused_statistics_name(&table_key, columns)),
            table: table_key,
            kinds,
            columns: columns.to_vec(),
            owner: Some(String::from(self.current_role())),
            stattarget: None,
        };
        self.active_catalog_mut().create_statistics_ext(def);
        Ok(())
    }

    /// `<table>_<columns>_stat`, numbered from 1 while taken, in the
    /// table's schema.
    fn unused_statistics_name(&self, table_key: &str, columns: &[String]) -> String {
        let stem = format!("{}_{}_stat", bare_of(table_key), columns.join("_"));
        let cat = self.active_catalog();
        let mut key = sibling_key(table_key, &stem);
        let mut n = 0;
        while cat.statistics_ext_def(&key).is_some() {
            n += 1;
            key = sibling_key(table_key, &format!("{stem}{n}"));
        }
        key
    }

    fn exec_drop_statistics(
        &mut self,
        names: &[String],
        if_exists: bool,
    ) -> Result<(), EngineError> {
        let mut keys = Vec::new();
        for name in names {
            match self.find_statistics(name)? {
                Some(key) => {
                    self.require_statistics_owner(&key, name)?;
                    keys.push(key);
                }
                None if if_exists => self.notice(format!("{}, skipping", missing(name))),
                None => return Err(refused(missing(name))),
            }
        }
        for key in keys {
            self.active_catalog_mut().drop_statistics_ext(&key);
        }
        Ok(())
    }

    pub(crate) fn rename_statistics(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        let key = self.statistics_named(name)?;
        let new_key = sibling_key(&key, new_name);
        self.move_statistics(&key, &new_key)
    }

    fn set_statistics_schema(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let key = self.statistics_named(name)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let new_key = self.qualified_creation_key(&qualified_key(schema, bare_of(&key)));
        if new_key == key {
            return Ok(());
        }
        self.move_statistics(&key, &new_key)
    }

    fn move_statistics(&mut self, key: &str, new_key: &str) -> Result<(), EngineError> {
        if !self.active_catalog_mut().rekey_statistics_ext(key, new_key) {
            return Err(refused(format!(
                "statistics object \"{}\" already exists in schema \"{}\"",
                bare_of(new_key),
                schema_of(new_key)
            )));
        }
        Ok(())
    }

    pub(crate) fn set_statistics_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.statistics_named(name)?;
        if let Some(def) = self.active_catalog_mut().statistics_ext_mut(&key) {
            def.owner = Some(String::from(role));
        }
        Ok(())
    }

    fn set_statistics_target(
        &mut self,
        name: &str,
        if_exists: bool,
        target: Option<i64>,
    ) -> Result<(), EngineError> {
        let Some(key) = self.find_statistics(name)? else {
            if if_exists {
                self.notice(format!("{}, skipping", missing(name)));
                return Ok(());
            }
            return Err(refused(missing(name)));
        };
        self.require_statistics_owner(&key, name)?;
        let target = match target {
            None | Some(-1) => None,
            Some(t) if t < -1 => {
                return Err(refused(format!("statistics target {t} is too low")));
            }
            Some(t) if t > 10_000 => {
                self.warning(String::from("lowering statistics target to 10000"));
                Some(10_000)
            }
            Some(t) => Some(i16::try_from(t).expect("checked range")),
        };
        if let Some(def) = self.active_catalog_mut().statistics_ext_mut(&key) {
            def.stattarget = target;
        }
        Ok(())
    }

    /// The objects in `schema` on tables elsewhere, which `DROP SCHEMA`
    /// names; one on a table of the schema goes with its table. Each one's
    /// key and its name as a message shows it.
    pub(crate) fn statistics_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        let here = |key: &str| spg_sql::namespace::is_qualified(key) && schema_of(key) == schema;
        self.active_catalog()
            .statistics_ext()
            .iter()
            .filter(|s| here(&s.name) && !here(&s.table))
            .map(|s| (s.name.clone(), spg_sql::namespace::display_key(&s.name)))
            .collect()
    }
}
