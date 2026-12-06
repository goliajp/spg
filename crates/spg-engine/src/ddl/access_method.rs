use alloc::format;

use spg_sql::namespace::bare_of;
use spg_storage::{PartitionRole, StorageError};

use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn alter_table_access_method(
        &self,
        table: &str,
        method: Option<&str>,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let name = bare_of(table);
        if cat.has_view(table)
            || cat.has_sequence(table)
            || cat
                .materialized_views()
                .contains_key(&self.relation_key(table))
        {
            return Err(EngineError::Raised {
                sqlstate: "42809".into(),
                message: format!("\"{name}\" is not a table"),
            });
        }
        let relation = cat
            .get(table)
            .ok_or_else(|| StorageError::TableNotFound { name: table.into() })?;
        let method = method
            .or_else(|| self.session_param("default_table_access_method"))
            .unwrap_or("heap");
        let kind = crate::system_catalog::ACCESS_METHODS
            .iter()
            .find_map(|&(_, candidate, _, kind)| (candidate == method).then_some(kind));
        match kind {
            None => Err(EngineError::Raised {
                sqlstate: "42704".into(),
                message: format!("access method \"{method}\" does not exist"),
            }),
            Some("i") => Err(EngineError::Raised {
                sqlstate: "55000".into(),
                message: format!("access method \"{method}\" is not of type TABLE"),
            }),
            // a partitioned parent would need to retain the method as a default for new children
            Some("t")
                if matches!(
                    relation.schema().partitioned_as(),
                    Some(PartitionRole::Parent { .. })
                ) =>
            {
                Err(EngineError::Raised {
                    sqlstate: "0A000".into(),
                    message: "setting the access method of a partitioned table is not supported"
                        .into(),
                })
            }
            Some("t") if method == "heap" => Ok(()),
            Some(_) => Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: format!("table access method \"{method}\" is not supported"),
            }),
        }
    }
}
