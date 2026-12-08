//! The collation a composite type's field declares, judged as PostgreSQL
//! 18.6 judges a column's: an unknown name is refused, as is a COLLATE on
//! a type that takes none.

use alloc::string::{String, ToString};

use spg_storage::DataType;

use super::collations::Found;
use crate::{Engine, EngineError};

impl Engine {
    /// The collation kept for a field of type `ty` (a user type keyed
    /// `user`) that declares `written`.
    pub(crate) fn field_collation(
        &mut self,
        written: Option<String>,
        ty: DataType,
        user: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        let Some(written) = written else {
            return Ok(None);
        };
        if let Some(shown) = super::domain_type::not_collatable(self.active_catalog(), ty, user) {
            return Err(crate::collate::not_collatable_error(&shown));
        }
        Ok(Some(
            match self
                .find_collation(&written)
                .map_err(EngineError::Unsupported)?
            {
                Some(Found::Builtin(_, name)) => name.to_string(),
                Some(Found::User(key)) => key,
                None if crate::collate::is_known(&written) && !self.unlisted_declared(&written) => {
                    written
                }
                None => return Err(crate::collate::unknown_collation_error(&written, false)),
            },
        ))
    }
}
