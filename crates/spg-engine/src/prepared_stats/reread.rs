//! A prepared statement read again once the search path binds a bare type
//! name otherwise than when it was prepared: PostgreSQL 18.6 analyzes a
//! prepared statement again after `search_path` changes, so `NULL::text`
//! prepared under `search_path = s, pg_catalog` names `s.text` there and
//! the built-in once the path no longer lists `s`; a statement whose
//! result would change type is refused as PostgreSQL refuses it.

use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::{ColumnSchema, DataType};

use crate::{Engine, EngineError};

/// The type of each result column, a user type by its name.
fn shape(cols: &[ColumnSchema]) -> Vec<(DataType, [Option<&str>; 3])> {
    fn named(c: &ColumnSchema) -> [Option<&str>; 3] {
        [
            c.user_enum_type.as_deref(),
            c.user_composite_type.as_deref(),
            c.user_domain_type.as_deref(),
        ]
    }
    cols.iter().map(|c| (c.ty, named(c))).collect()
}

impl Engine {
    /// Read the text of the statement prepared as `name` again when the
    /// type names the path shadows changed since it was read.
    pub(super) fn reread_prepared(&mut self, name: &str) -> Result<(), EngineError> {
        let types = self.parse_types();
        let Some(entry) = self.sess().prepared_statements.get(name) else {
            return Ok(());
        };
        if entry.types == types {
            return Ok(());
        }
        let (source, declared) = (entry.source.clone(), entry.param_types.clone());
        let old = entry.body.clone();
        let Statement::Prepare { mut body, .. } = self.parse_leaving_collations(&source, false)?.0
        else {
            return Ok(());
        };
        crate::nested_joins::rewrite(self.active_catalog(), &mut body);
        let (inferred, result) = self.describe_prepared_typed(&body, &declared)?;
        let (_, before) = self.describe_prepared_typed(&old, &declared)?;
        if shape(&before) != shape(&result) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
                message: alloc::string::String::from("cached plan must not change result type"),
            });
        }
        let zone_bind = self.zone_bind(&body, &declared, inferred);
        let result_types = super::result_types(&body, &result, &declared);
        let prepared = alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements);
        if let Some(entry) = prepared.get_mut(name) {
            (entry.body, entry.zone_bind, entry.result_types) = (*body, zone_bind, result_types);
            entry.types = types;
        }
        Ok(())
    }
}
