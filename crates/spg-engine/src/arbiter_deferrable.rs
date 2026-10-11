//! `INSERT … ON CONFLICT` cannot arbitrate on a DEFERRABLE PK/UNIQUE
//! constraint: whether a row conflicts is not settled until the constraint
//! is checked, so PostgreSQL 18.6 refuses the statement (55000) once there
//! is a row to check, whether or not it would conflict.

use alloc::vec::Vec;

use crate::EngineError;
use crate::constraints::{Arbiter, ArbiterKey};

pub(crate) fn refuse(
    table: &spg_storage::Table,
    arbiters: &[Arbiter],
    rows: usize,
) -> Result<(), EngineError> {
    let ucs = &table.schema().uniqueness_constraints;
    let deferrable = |c: &Vec<usize>| ucs.iter().any(|uc| uc.deferrable && uc.columns == *c);
    let refused = arbiters
        .iter()
        .any(|a| matches!(&a.key, ArbiterKey::Columns(c) if deferrable(c)));
    if rows > 0 && refused {
        return Err(EngineError::Unsupported(
            "ON CONFLICT does not support deferrable unique constraints/exclusion constraints \
             as arbiters"
                .into(),
        ));
    }
    Ok(())
}
