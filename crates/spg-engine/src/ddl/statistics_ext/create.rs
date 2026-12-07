//! Creation and naming of extended statistics objects.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SrcToken, StatisticsKey};
use spg_sql::namespace::{bare_of, qualified_key, split_key};
use spg_storage::{StatisticsExtDef, TableSchema};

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
        keys: &[StatisticsKey],
        table: &str,
    ) -> Result<(), EngineError> {
        let schema = self.statistics_table(table)?;
        let table_key = schema.name.clone();
        let database = self.session_param("spg.database").unwrap_or("spg");
        for key in keys {
            if let StatisticsKey::Parenthesized {
                qualifier,
                name,
                token,
            } = key
            {
                bind_parenthesized_column(schema, database, qualifier, name, *token)?;
            }
        }
        let cat = self.active_catalog();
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
        let columns = statistics_column_names(schema, keys)?;
        let kinds = kind_letters(kinds)?;
        let def = StatisticsExtDef {
            name: key.unwrap_or_else(|| self.unused_statistics_name(&table_key, keys)),
            table: table_key,
            kinds,
            columns,
            owner: Some(String::from(self.current_role())),
            stattarget: None,
        };
        self.active_catalog_mut().create_statistics_ext(def);
        Ok(())
    }

    fn statistics_table(&self, table: &str) -> Result<&TableSchema, EngineError> {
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
        let schema = t.schema();
        self.require_owner(Some(self.table_owner(schema)), || {
            format!("table {}", bare_of(&schema.name))
        })?;
        Ok(schema)
    }

    /// Generate a name in the table's schema from the written key syntax.
    fn unused_statistics_name(&self, table_key: &str, keys: &[StatisticsKey]) -> String {
        let parts: Vec<_> = keys.iter().map(StatisticsKey::name_component).collect();
        let stem = format!("{}_{}_stat", bare_of(table_key), parts.join("_"));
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

fn statistics_column_names(
    schema: &TableSchema,
    keys: &[StatisticsKey],
) -> Result<Vec<String>, EngineError> {
    let mut columns = Vec::with_capacity(keys.len());
    for key in keys {
        let column = key.column_name();
        if !schema.columns.iter().any(|entry| entry.name == column) {
            return Err(refused(format!("column \"{column}\" does not exist")));
        }
        columns.push(String::from(column));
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
    Ok(columns)
}

fn bind_parenthesized_column(
    schema: &TableSchema,
    database: &str,
    qualifier: &[String],
    column: &str,
    token: SrcToken,
) -> Result<(), EngineError> {
    let (table_schema, table_name) = split_key(&schema.name);
    let at = |sqlstate: &'static str, message: String| EngineError::At {
        inner: Box::new(EngineError::Raised {
            sqlstate: sqlstate.into(),
            message,
        }),
        token,
    };
    let column_ref = || {
        qualifier
            .iter()
            .map(String::as_str)
            .chain([column])
            .collect::<Vec<_>>()
            .join(".")
    };
    let table = match qualifier {
        [] => None,
        [table] => Some((table_schema, table.as_str())),
        [schema, table] => Some((schema.as_str(), table.as_str())),
        [db, schema, table] if db == database => Some((schema.as_str(), table.as_str())),
        _ => {
            return Err(at(
                "0A000",
                format!(
                    "cross-database references are not implemented: {}",
                    column_ref()
                ),
            ));
        }
    };
    if let Some((schema, table)) = table {
        if table != table_name {
            return Err(at(
                "42P01",
                format!("missing FROM-clause entry for table \"{table}\""),
            ));
        }
        if schema != table_schema {
            return Err(at(
                "42P01",
                format!(
                    "invalid reference to FROM-clause entry for table \"{table}\"\nDETAIL:  There is an entry for table \"{table}\", but it cannot be referenced from this part of the query."
                ),
            ));
        }
    }
    if schema.columns.iter().any(|entry| entry.name == column) {
        return Ok(());
    }
    if crate::select::SYSTEM_COLUMNS.contains(&column) {
        return Err(EngineError::Raised {
            sqlstate: "0A000".into(),
            message: "statistics creation on system columns is not supported".into(),
        });
    }
    let name = if qualifier.is_empty() {
        format!("\"{column}\"")
    } else {
        column_ref()
    };
    Err(at("42703", format!("column {name} does not exist")))
}
