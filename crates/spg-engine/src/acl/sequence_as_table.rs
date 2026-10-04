//! A sequence named where GRANT and REVOKE name tables: it takes the
//! privileges a sequence can hold, with PostgreSQL's warning for the rest.

use spg_storage::priv_bits;

use crate::{Engine, EngineError};

impl Engine {
    /// A column list on a sequence: PostgreSQL warns, then finds no column.
    pub(super) fn refuse_sequence_columns(&mut self, seq: &str, column: &str) -> EngineError {
        let rel = spg_sql::namespace::relname(seq);
        self.warning(alloc::format!(
            "sequence \"{rel}\" only supports SELECT column privileges"
        ));
        EngineError::Unsupported(alloc::format!(
            "column \"{column}\" of relation \"{rel}\" does not exist"
        ))
    }

    /// `mask` (or a sequence's ALL, for `all`) applied to `seq`.
    pub(super) fn grant_sequence_as_table(
        &mut self,
        seq: &str,
        all: bool,
        mask: u16,
        change: &crate::acl::list::Change<'_>,
    ) -> Result<(), EngineError> {
        let mut mask = if all { priv_bits::ALL_SEQUENCE } else { mask };
        if mask & !priv_bits::ALL_SEQUENCE != 0 {
            self.warning(alloc::format!(
                "sequence \"{}\" only supports USAGE, SELECT, and UPDATE privileges",
                spg_sql::namespace::relname(seq)
            ));
            mask &= priv_bits::ALL_SEQUENCE;
        }
        let change = crate::acl::list::Change { mask, ..*change };
        self.acl_apply_sequence(seq, &change)
    }
}
