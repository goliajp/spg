//! `COPY t [(cols)] TO` reads the table as `SELECT cols FROM t` would, so it
//! takes the same SELECT gate: table-wide, or on every column it emits.
//! `COPY (query) TO` needs nothing here, its query passes the statement gate.

use alloc::string::String;

use crate::acl::ColRead;
use crate::{Engine, EngineError};

impl Engine {
    /// Checked on the relation the COPY bound (its key, so a bare name is
    /// not looked up again along the path), after its columns are known to
    /// exist, which is PostgreSQL's order.
    pub(crate) fn copy_to_read_gate(
        &self,
        table: &str,
        qualified: bool,
        columns: Option<&[String]>,
    ) -> Result<(), EngineError> {
        let Some(key) = self
            .active_catalog()
            .get_written(table, qualified)
            .map(|t| t.schema().name.clone())
        else {
            return Ok(());
        };
        let read = match columns {
            None => ColRead {
                all: true,
                ..ColRead::default()
            },
            Some(cols) => ColRead {
                all: false,
                cols: cols.iter().cloned().collect(),
            },
        };
        self.acl_require_read(&key, &read)
    }
}
