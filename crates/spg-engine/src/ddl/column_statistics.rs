//! `ALTER TABLE … ALTER COLUMN c SET STATISTICS n`: the column's
//! `attstattarget`, held as PostgreSQL 18.6 holds it — `-1` and `DEFAULT`
//! are the default, below -1 is refused, above 10000 is lowered with a
//! warning.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;

use spg_storage::StorageError;

use crate::{Engine, EngineError};

const MAX_TARGET: i64 = 10_000;

impl Engine {
    pub(crate) fn alter_column_set_statistics(
        &mut self,
        tbl: &str,
        column: &str,
        target: Option<i64>,
    ) -> Result<(), EngineError> {
        let target = match target {
            Some(n) if n < -1 => {
                return Err(EngineError::Raised {
                    sqlstate: Cow::Borrowed("22023"),
                    message: format!("statistics target {n} is too low"),
                });
            }
            None | Some(-1) => None,
            Some(n) if n > MAX_TARGET => {
                self.warning(String::from("lowering statistics target to 10000"));
                Some(MAX_TARGET)
            }
            Some(n) => Some(n),
        };
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let Some(col) = table
            .schema_mut()
            .columns
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(column))
        else {
            return Err(EngineError::Unsupported(format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                spg_sql::namespace::relname(tbl)
            )));
        };
        col.stattarget = target.map(|n| i16::try_from(n).expect("within 0..=10000"));
        Ok(())
    }
}
