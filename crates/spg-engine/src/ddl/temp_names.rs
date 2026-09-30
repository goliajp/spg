//! The name a temporary relation is known by in its session.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    /// The bare name a temporary relation takes, from the key `CREATE`
    /// placed it at: a written schema is refused as on PostgreSQL 18.6, and
    /// the search path plays no part, the temporary namespace coming first
    /// on it.
    pub(super) fn temp_logical(
        &self,
        key: &str,
        written_qualified: bool,
    ) -> Result<String, EngineError> {
        if written_qualified {
            return Err(EngineError::Unsupported(String::from(
                "cannot create temporary relation in non-temporary schema",
            )));
        }
        Ok(String::from(spg_sql::namespace::bare_of(key)))
    }
}
