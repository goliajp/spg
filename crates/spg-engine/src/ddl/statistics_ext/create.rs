//! Creation and naming of extended statistics objects.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, qualified_key};
use spg_storage::StatisticsExtDef;

use super::{refused, sibling_key, written};
use crate::{Engine, EngineError};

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
    pub(super) fn exec_create_statistics(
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
}
