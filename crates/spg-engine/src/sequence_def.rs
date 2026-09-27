//! A sequence's definition from its options — `CREATE SEQUENCE`'s and an
//! identity column's, which PostgreSQL gives the same grammar and the same
//! defaults.

use alloc::string::String;

use spg_sql::ast::{SeqBound, SequenceOptions, SequenceOwnedBy};
use spg_storage::{ColumnSchema, DataType, SequenceDataType, SequenceDef};

use crate::{Engine, EngineError};

pub(crate) fn sequence_def(
    name: String,
    dt: SequenceDataType,
    options: SequenceOptions,
    owner: String,
) -> Result<SequenceDef, EngineError> {
    let increment = options.increment.unwrap_or(1);
    if increment == 0 {
        return Err(EngineError::Unsupported(
            "INCREMENT must not be zero".into(),
        ));
    }
    let (def_min, def_max) = dt.default_bounds(increment > 0);
    let min_value = match options.min_value {
        None | Some(SeqBound::NoBound) => def_min,
        Some(SeqBound::Value(n)) => n,
    };
    let max_value = match options.max_value {
        None | Some(SeqBound::NoBound) => def_max,
        Some(SeqBound::Value(n)) => n,
    };
    if min_value > max_value {
        return Err(EngineError::Unsupported(alloc::format!(
            "MINVALUE ({min_value}) must be <= MAXVALUE ({max_value})"
        )));
    }
    let start = options
        .start
        .unwrap_or(if increment > 0 { min_value } else { max_value });
    // v7.39 (round 244) — PG splits the refusal into two named cases
    // (22023): below MINVALUE and above MAXVALUE.
    if start < min_value {
        return Err(EngineError::Unsupported(alloc::format!(
            "START value ({start}) cannot be less than MINVALUE ({min_value})"
        )));
    }
    if start > max_value {
        return Err(EngineError::Unsupported(alloc::format!(
            "START value ({start}) cannot be greater than MAXVALUE ({max_value})"
        )));
    }
    let cache = options.cache.unwrap_or(1);
    if cache < 1 {
        return Err(EngineError::Unsupported("CACHE must be >= 1".into()));
    }
    let owned_by = match options.owned_by {
        None | Some(SequenceOwnedBy::None) => None,
        Some(SequenceOwnedBy::Column { table, column }) => Some((table, column)),
    };
    Ok(SequenceDef {
        name,
        data_type: dt,
        start,
        increment,
        min_value,
        max_value,
        cache,
        cycle: options.cycle.unwrap_or(false),
        owned_by,
        last_value: start,
        is_called: false,
        // v7.39 (read01 round 60) — whoever creates it owns it.
        owner: Some(owner),
        acl: alloc::vec::Vec::new(),
    })
}

impl Engine {
    /// An identity column's sequence, made when the column is: typed as
    /// the column, owned by it, and stepping as its options say. It used
    /// to appear at the first INSERT with PostgreSQL's defaults whatever
    /// the column declared, so `START WITH 10 INCREMENT BY 5` handed out
    /// 1, 2, 3.
    pub(crate) fn create_identity_sequence(
        &mut self,
        table_key: &str,
        col: &ColumnSchema,
        name: Option<String>,
        options: SequenceOptions,
    ) -> Result<String, EngineError> {
        let dt = match col.ty {
            DataType::SmallInt => SequenceDataType::SmallInt,
            DataType::Int => SequenceDataType::Int,
            _ => SequenceDataType::BigInt,
        };
        let name = name.unwrap_or_else(|| alloc::format!("{table_key}_{}_seq", col.name));
        let mut def = sequence_def(name, dt, options, String::from(self.current_role()))?;
        def.owned_by = Some((String::from(table_key), col.name.clone()));
        if let Some(existing) = self.active_catalog().sequence(&def.name) {
            // The column's own implicit sequence, made early, is replaced;
            // anything else of that name is in the way, as in PostgreSQL.
            if existing.owned_by != def.owned_by {
                return Err(EngineError::Unsupported(alloc::format!(
                    "relation \"{}\" already exists",
                    def.name
                )));
            }
            let _ = self.active_catalog_mut().drop_sequence(&def.name);
        }
        let name = def.name.clone();
        self.active_catalog_mut()
            .create_sequence(def, false)
            .map_err(EngineError::Storage)?;
        Ok(name)
    }

    /// Every identity column of a table just created.
    pub(crate) fn create_identity_sequences(
        &mut self,
        table_key: &str,
        specs: alloc::vec::Vec<(String, SequenceOptions)>,
    ) -> Result<(), EngineError> {
        for (column, options) in specs {
            let col = self.active_catalog().get(table_key).and_then(|t| {
                t.schema()
                    .columns
                    .iter()
                    .find(|c| c.name == column)
                    .cloned()
            });
            if let Some(col) = col {
                self.create_identity_sequence(table_key, &col, None, options)?;
            }
        }
        Ok(())
    }
}

impl Engine {
    /// An identity column added to a table that has rows: each row takes
    /// the sequence's next value, in the table's order, as PostgreSQL
    /// 18.6 fills them. They were left NULL in a NOT NULL column.
    pub(crate) fn fill_identity_column(
        &mut self,
        table_key: &str,
        pos: usize,
        seq: &str,
    ) -> Result<(), EngineError> {
        let snapshot = self.current_snapshot();
        let visible: alloc::vec::Vec<usize> = match self.active_catalog().get(table_key) {
            Some(t) => (0..t.rows().len())
                .filter(|&i| t.is_row_visible(i, &snapshot))
                .collect(),
            None => return Ok(()),
        };
        let mut values = alloc::vec::Vec::with_capacity(visible.len());
        for _ in &visible {
            let v = self
                .active_catalog_mut()
                .sequence_next_value(seq)
                .map_err(EngineError::Storage)?;
            values.push(v);
        }
        let Some(t) = self.active_catalog_mut().get_mut(table_key) else {
            return Ok(());
        };
        let (ty, name) = {
            let c = &t.schema().columns[pos];
            (c.ty, c.name.clone())
        };
        for (i, v) in visible.into_iter().zip(values) {
            let mut row = t.rows()[i].values.clone();
            row[pos] = crate::coerce_value(spg_storage::Value::BigInt(v), ty, &name, pos)?;
            t.update_row(i, row)?;
        }
        Ok(())
    }
}
