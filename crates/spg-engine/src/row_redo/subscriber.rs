//! A committed transaction's row changes as statements a subscriber runs.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::Value;
use spg_storage::keyed_redo::{KeyedChange, TableChanges};

use crate::EngineError;

/// An identifier as SQL writes it, quoted whatever it is.
fn quoted(ident: &str) -> String {
    alloc::format!("\"{}\"", ident.replace('"', "\"\""))
}

impl crate::Engine {
    /// A subscriber's view of `tables`: one statement per change, naming
    /// columns by name and each table by its schema and name, for the
    /// subscriber to run under its own constraints — its tables are its
    /// own, and may hold rows the publisher never sent.
    ///
    /// # Errors
    /// `Unsupported` for a table or column the subscriber does not have;
    /// a value its column's type cannot render.
    pub fn row_change_statements(
        &self,
        tables: &[TableChanges],
    ) -> Result<Vec<String>, EngineError> {
        let mut out = Vec::new();
        for tc in tables {
            let t = self.active_catalog().get_by_key(&tc.table).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "relation \"{}\" does not exist on the subscriber",
                    spg_sql::namespace::display_key(&tc.table)
                ))
            })?;
            let cols = &t.schema().columns;
            let local = |name: &str| {
                cols.iter().find(|c| c.name == name).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "column \"{name}\" of \"{}\" does not exist on the subscriber",
                        spg_sql::namespace::display_key(&tc.table)
                    ))
                })
            };
            let lit = |name: &str, v: &Value<'static>| -> Result<String, EngineError> {
                let ty = local(name)?.ty;
                Ok(
                    crate::substitute::value_to_literal_expr_typed(v.clone(), Some(ty))?
                        .to_string(),
                )
            };
            let (schema, bare) = spg_sql::namespace::split_key(&tc.table);
            let target = alloc::format!("{}.{}", quoted(schema), quoted(bare));
            // The subscriber computes its own generated columns.
            let written: Vec<usize> = (0..tc.columns.len())
                .filter(|&i| local(&tc.columns[i]).is_ok_and(|c| c.generated_stored_expr.is_none()))
                .collect();
            let key_match = |key: &[Value<'static>]| -> Result<String, EngineError> {
                let mut parts = Vec::new();
                for (&pos, v) in tc.key.iter().zip(key) {
                    let name = &tc.columns[pos];
                    parts.push(alloc::format!("{} = {}", quoted(name), lit(name, v)?));
                }
                Ok(parts.join(" AND "))
            };
            for change in &tc.changes {
                out.push(match change {
                    KeyedChange::Insert { row } => {
                        let names: Vec<String> =
                            written.iter().map(|&i| quoted(&tc.columns[i])).collect();
                        let values = written
                            .iter()
                            .map(|&i| lit(&tc.columns[i], &row[i]))
                            .collect::<Result<Vec<_>, _>>()?;
                        alloc::format!(
                            "INSERT INTO {target} ({}) VALUES ({})",
                            names.join(", "),
                            values.join(", ")
                        )
                    }
                    KeyedChange::Update { key, row } => {
                        let sets = written
                            .iter()
                            .map(|&i| {
                                Ok(alloc::format!(
                                    "{} = {}",
                                    quoted(&tc.columns[i]),
                                    lit(&tc.columns[i], &row[i])?
                                ))
                            })
                            .collect::<Result<Vec<_>, EngineError>>()?;
                        alloc::format!(
                            "UPDATE {target} SET {} WHERE {}",
                            sets.join(", "),
                            key_match(key)?
                        )
                    }
                    KeyedChange::Delete { key } => {
                        alloc::format!("DELETE FROM {target} WHERE {}", key_match(key)?)
                    }
                    _ => {
                        return Err(EngineError::Unsupported(
                            "row redo: a change of an unknown kind".into(),
                        ));
                    }
                });
            }
        }
        Ok(out)
    }
}
