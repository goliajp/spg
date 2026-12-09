//! USAGE on the types a view's query names: PostgreSQL 18.6 refuses `CREATE VIEW v AS SELECT 1
//! WHERE NULL::e IS NULL` for a role without USAGE on `e`, though the same query runs, and CREATE
//! TABLE AS checks only the columns it makes. The refusal carries no position, as PG's does not.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectStatement};

use super::view_routines::{each_node, element_of};
use crate::{Engine, EngineError};

impl Engine {
    /// USAGE on the built-in type of each column a view makes, then on each type its query casts
    /// to, wherever the cast is. A view a log replays was made where its role could use them: a
    /// release before 9.2.0 checked only the columns, and its view must not keep the log from
    /// opening.
    pub(crate) fn require_view_type_usage(
        &self,
        body: &SelectStatement,
        columns: &[(String, spg_storage::DataType)],
    ) -> Result<(), EngineError> {
        if crate::replay_mode::active() {
            return Ok(());
        }
        for (_, ty) in columns {
            self.require_data_type_usage(*ty)?;
        }
        let mut sel = body.clone();
        let mut written: Vec<String> = Vec::new();
        each_node(&mut sel, &mut |n| {
            if let Expr::Cast {
                target: CastTarget::Named(ty),
                ..
            } = n
            {
                written.push(ty.clone());
            }
        });
        let cat = self.active_catalog();
        written
            .iter()
            .try_for_each(|t| self.require_written_type_usage(element_of(cat, t).0))
    }
}
