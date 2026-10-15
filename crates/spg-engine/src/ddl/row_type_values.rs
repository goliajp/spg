//! Values stored as a table's row type follow its columns. A field is
//! stored under its column's name, so without this a dropped column's value
//! came back under a later column of the same name, and a renamed column
//! read NULL; PostgreSQL keeps fields by position and shows neither.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{CompositeDef, TypeUse, Value};

use crate::{Engine, EngineError};

/// What happened to one column of the table.
pub(super) enum Change<'a> {
    Add(usize),
    Drop(&'a str),
    Rename(&'a str, &'a str),
}

impl Engine {
    /// `ALTER TABLE … ADD COLUMN`, and the new field in stored arrays.
    pub(super) fn add_column_to_row_type(
        &mut self,
        tbl: &str,
        column: spg_sql::ast::ColumnDef,
        if_not_exists: bool,
        position: Option<spg_sql::ast::ColumnPosition>,
    ) -> Result<(), EngineError> {
        let held = self.held_row_type(tbl);
        self.alter_add_column(tbl, column, if_not_exists, position)?;
        let Some((key, old)) = held else {
            return Ok(());
        };
        let cat = self.active_catalog();
        let added = cat.get(tbl).and_then(|t| {
            let cols = &t.schema().columns;
            let known = |n: &str| old.fields.iter().any(|(f, _)| f == n);
            (cols.len() > old.fields.len())
                .then(|| cols.iter().position(|c| !known(&c.name)))
                .flatten()
        });
        match added {
            Some(at) => self.follow_row_type_change(&key, &old, &Change::Add(at)),
            None => Ok(()),
        }
    }

    /// `tbl`'s key and row type, when a column of some table holds it.
    pub(super) fn held_row_type(&self, tbl: &str) -> Option<(String, CompositeDef)> {
        let cat = self.active_catalog();
        let key = cat.get(tbl)?.schema().name.clone();
        let held = cat
            .type_uses(&key)
            .iter()
            .any(|u| matches!(u, TypeUse::Column { .. }));
        let def = crate::plpgsql::row_types::composite_def(cat, &key)?.into_owned();
        held.then_some((key, def))
    }

    /// Rewrite every stored value of row type `key` (as `old` described it)
    /// for `change`, in every version of every row holding one.
    pub(super) fn follow_row_type_change(
        &mut self,
        key: &str,
        old: &CompositeDef,
        change: &Change<'_>,
    ) -> Result<(), EngineError> {
        for u in self.active_catalog().type_uses(key) {
            let TypeUse::Column { table, column } = u else {
                continue;
            };
            let cat = self.active_catalog();
            let Some(t) = cat.get(&table) else {
                continue;
            };
            let Some(pos) = t.schema().columns.iter().position(|c| c.name == column) else {
                continue;
            };
            if t.has_cold_rows_fast() && t.count_cold_locators() > 0 {
                return Err(EngineError::Unsupported(alloc::format!(
                    "cold-tier rows exist for table {table}; run COMPACT and retry"
                )));
            }
            let mut rewritten: Vec<(usize, Vec<Value<'static>>)> = Vec::new();
            for (i, row) in t.rows().iter().enumerate() {
                let Some(v) = row.values.get(pos) else {
                    continue;
                };
                if let Some(nv) = rekeyed(v, old, change, cat) {
                    let mut values = row.values.clone();
                    values[pos] = nv;
                    rewritten.push((i, values));
                }
            }
            let t = self.active_catalog_mut().get_mut(&table).ok_or_else(|| {
                EngineError::Storage(spg_storage::StorageError::TableNotFound {
                    name: table.clone(),
                })
            })?;
            for (i, values) in rewritten {
                t.update_row(i, values)?;
            }
        }
        Ok(())
    }
}

/// `v` after `change`: a stored row's fields by name, an array's elements
/// by position; `None` when nothing in it changes.
fn rekeyed(
    v: &Value<'_>,
    old: &CompositeDef,
    change: &Change<'_>,
    cat: &spg_storage::Catalog,
) -> Option<Value<'static>> {
    use crate::json::JsonValue;
    match v {
        Value::Json(_) if matches!(change, Change::Add(_)) => None,
        Value::Json(src) => {
            let JsonValue::Object(mut entries) = crate::json::parse(src).ok()? else {
                return None;
            };
            match change {
                Change::Drop(name) => entries.retain(|(k, _)| k != name),
                Change::Add(_) => {}
                Change::Rename(from, to) => entries
                    .iter_mut()
                    .filter(|(k, _)| k == from)
                    .for_each(|(k, _)| *k = String::from(*to)),
            }
            Some(Value::json(JsonValue::Object(entries).to_json_text()))
        }
        Value::TextArray(items) => {
            let (at, add) = match change {
                Change::Drop(name) => (old.fields.iter().position(|(f, _)| f == name)?, false),
                Change::Add(at) => (*at, true),
                Change::Rename(..) => return None,
            };
            let items = items
                .iter()
                .map(|item| {
                    let text = item.as_ref()?;
                    let record = Value::text(text.clone());
                    match crate::eval::apply_composite_cast_pub(record, old, Some(cat)) {
                        Ok(Value::Composite(mut fields)) if at <= fields.len() => {
                            if add {
                                fields.insert(at, (String::new(), Value::Null));
                            } else if at < fields.len() {
                                fields.remove(at);
                            }
                            Some(crate::eval::value_to_text(&Value::Composite(fields)))
                        }
                        _ => Some(text.clone()),
                    }
                })
                .collect();
            Some(Value::TextArray(items))
        }
        _ => None,
    }
}
