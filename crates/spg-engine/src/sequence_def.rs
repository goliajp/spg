//! A sequence's definition from its options — `CREATE SEQUENCE`'s and an
//! identity column's, which PostgreSQL gives the same grammar and the same
//! defaults — and the ALTERs that make, change and drop identity columns.

use alloc::string::String;

use spg_sql::ast::{SeqBound, SequenceOptions, SequenceOwnedBy};
use spg_storage::{ColumnSchema, DataType, SequenceDataType, SequenceDef, StorageError};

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
    crate::ddl::sequence_checks::check_bounds(min_value, max_value)?;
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
        unlogged: false,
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
        acl: None,
    })
}

impl Engine {
    /// An identity column's sequence, made when the column is: typed as
    /// the column, owned by it, and stepping as its options say.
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
        let key = (self.active_catalog().get(table_key))
            .map_or_else(|| String::from(table_key), |t| t.schema().name.clone());
        let table_key = key.as_str();
        let given = name.is_some();
        // beside its table, as PostgreSQL has it
        let name = match name {
            Some(n) => Self::renamed_relation_key(table_key, spg_sql::namespace::bare_of(&n)),
            None => alloc::format!("{table_key}_{}_seq", col.name),
        };
        let mut def = sequence_def(name, dt, options, String::from(self.current_role()))?;
        def.owned_by = Some((String::from(table_key), col.name.clone()));
        // the table's sequence is as logged as the table
        def.unlogged = self
            .active_catalog()
            .get(table_key)
            .is_some_and(|t| t.schema().unlogged);
        def.acl = self.initial_acl_for(b'S', &def.name);
        if let Some(existing) = self.active_catalog().sequence(&def.name) {
            // The column's own implicit sequence, made early, is replaced;
            // anything else of that name is in the way, as in PostgreSQL.
            if existing.owned_by != def.owned_by {
                return Err(EngineError::Unsupported(alloc::format!(
                    "relation \"{}\" already exists",
                    spg_sql::namespace::relname(&def.name)
                )));
            }
            let _ = self.active_catalog_mut().drop_sequence(&def.name);
        }
        let name = def.name.clone();
        self.active_catalog_mut()
            .create_sequence(def, false)
            .map_err(EngineError::Storage)?;
        if given {
            self.active_catalog_mut()
                .keep_identity_sequence(table_key, &col.name, &name);
        }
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

impl Engine {
    /// v7.38 (read01, T28) — `ALTER COLUMN col DROP IDENTITY [IF EXISTS]`:
    /// de-generate an identity column into a plain column. Errors when the
    /// column is not an identity column, unless `IF EXISTS` was given.
    pub(crate) fn alter_column_drop_identity(
        &mut self,
        tbl: &str,
        column: String,
        if_exists: bool,
    ) -> Result<(), EngineError> {
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let pos = table
            .schema()
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&column))
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "ALTER COLUMN DROP IDENTITY: column {column:?} not in table {tbl:?}"
                ))
            })?;
        if !table.schema().columns[pos].auto_increment {
            if if_exists {
                // 9.0.0 — PG says so rather than staying silent; the
                // whole point of the IF EXISTS spelling is that the
                // operator wanted to know either way.
                self.notice(alloc::format!(
                    "column \"{column}\" of relation \"{rel}\" is not an identity column, \
                     skipping",
                    rel = spg_sql::namespace::relname(tbl)
                ));
                return Ok(());
            }
            // PG18.4: `column "a" of relation "t3" is not an identity column`.
            return Err(EngineError::Unsupported(alloc::format!(
                "column {column:?} of relation {tbl:?} is not an identity column"
            )));
        }
        table.schema_mut().columns[pos].auto_increment = false;
        // v7.38 (read01) — a dropped identity is a plain column: clear the
        // ALWAYS marker too so explicit INSERT values are accepted again.
        table.schema_mut().columns[pos].identity = None;
        let (table_key, column) = (
            table.schema().name.clone(),
            table.schema().columns[pos].name.clone(),
        );
        self.active_catalog_mut().forget_serial(&table_key, &column);
        Ok(())
    }

    /// 9.0.0 — `ALTER COLUMN c ADD GENERATED { ALWAYS | BY DEFAULT } AS
    /// IDENTITY`.
    ///
    /// PostgreSQL refuses a column that may be NULL or is already an
    /// identity column.
    pub(crate) fn alter_column_add_identity(
        &mut self,
        tbl: &str,
        column: &str,
        kind: spg_sql::ast::IdentityKind,
        seq_name: Option<String>,
        options: spg_sql::ast::SequenceOptions,
    ) -> Result<(), EngineError> {
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let pos = table
            .schema()
            .column_position(column)
            .ok_or_else(|| Self::identity_no_such_column(tbl, column))?;
        let col = &table.schema().columns[pos];
        if col.identity.is_some() {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{column}\" of relation \"{rel}\" is already an identity column",
                rel = spg_sql::namespace::relname(tbl)
            )));
        }
        if col.nullable {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{column}\" of relation \"{rel}\" must be declared NOT NULL \
                 before identity can be added",
                rel = spg_sql::namespace::relname(tbl)
            )));
        }
        let col = &mut table.schema_mut().columns[pos];
        col.auto_increment = true;
        col.identity = Some(kind);
        let col = col.clone();
        self.create_identity_sequence(tbl, &col, seq_name, options)
            .map(|_| ())
    }

    /// 9.0.0 — `ALTER COLUMN c SET GENERATED { ALWAYS | BY DEFAULT }`:
    /// change the flavour of a column that is already an identity one.
    /// The SET tail's catch-all swallowed it.
    pub(crate) fn alter_column_set_identity_kind(
        &mut self,
        tbl: &str,
        column: &str,
        kind: spg_sql::ast::IdentityKind,
    ) -> Result<(), EngineError> {
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let pos = table
            .schema()
            .column_position(column)
            .ok_or_else(|| Self::identity_no_such_column(tbl, column))?;
        if table.schema().columns[pos].identity.is_none() {
            // PG 18.6's sentence for the same shape on DROP IDENTITY.
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{column}\" of relation \"{rel}\" is not an identity column",
                rel = spg_sql::namespace::relname(tbl)
            )));
        }
        table.schema_mut().columns[pos].identity = Some(kind);
        Ok(())
    }

    /// PostgreSQL 18.6's wording for a column an identity ALTER names
    /// and the relation does not have.
    fn identity_no_such_column(tbl: &str, column: &str) -> EngineError {
        EngineError::Unsupported(alloc::format!(
            "column \"{column}\" of relation \"{rel}\" does not exist",
            rel = spg_sql::namespace::relname(tbl)
        ))
    }
}
