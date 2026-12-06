//! Ordinary table declarations within CREATE SCHEMA.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CreateTableStatement, Statement};
use spg_sql::namespace::{SEP, schema_of};

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    pub(super) fn check_schema_table_options(
        tables: &[CreateTableStatement],
        has_authorization: bool,
        if_not_exists: bool,
    ) -> Result<(), EngineError> {
        let message = match (tables.is_empty(), if_not_exists, has_authorization) {
            (false, true, _) => "CREATE SCHEMA IF NOT EXISTS cannot include schema elements",
            (false, false, true) => "CREATE SCHEMA table declarations require a plain schema name",
            _ => return Ok(()),
        };
        Err(EngineError::Raised {
            sqlstate: "0A000".into(),
            message: message.into(),
        })
    }

    pub(super) fn create_schema_tables(
        &mut self,
        schema: &str,
        tables: Vec<CreateTableStatement>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let mut path = self.active_catalog().effective_search_path();
        path.insert(0, schema.into());

        #[cfg(feature = "std")]
        {
            spg_storage::name_context::with_search_path(path, || {
                self.run_schema_tables(schema, tables, cancel)
            })
        }
        #[cfg(not(feature = "std"))]
        {
            let original = self.active_catalog().effective_search_path();
            self.active_catalog_mut().set_search_path(path);
            let result = self.run_schema_tables(schema, tables, cancel);
            self.active_catalog_mut().set_search_path(original);
            result
        }
    }

    fn run_schema_tables(
        &mut self,
        schema: &str,
        tables: Vec<CreateTableStatement>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        for mut table in tables {
            qualify_schema_element(schema, &mut table.name, &mut table.name_qualified)?;
            if table.temporary {
                return Err(EngineError::At {
                    token: table.name_token,
                    inner: Box::new(EngineError::Raised {
                        sqlstate: "42P16".into(),
                        message: "cannot create temporary relation in non-temporary schema".into(),
                    }),
                });
            }
            self.run_schema_element(Statement::CreateTable(table), cancel)?;
        }
        Ok(())
    }

    fn run_schema_element(
        &mut self,
        mut stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        crate::collate_assign::check_statement(self, &stmt)?;
        self.refuse_nested_types(&stmt)?;
        self.bind_written_relations(&mut stmt);
        self.check_target_schemas(&stmt)?;
        self.rewrite_for_run(&mut stmt);
        // the enclosing statement owns the catalog undo and the WAL entry
        self.dispatch_stmt_inner(stmt, cancel)?;
        Ok(())
    }
}

fn qualify_schema_element(
    schema: &str,
    name: &mut alloc::string::String,
    qualified: &mut bool,
) -> Result<(), EngineError> {
    if *qualified {
        let written = schema_of(name);
        if written != schema {
            return Err(EngineError::Raised {
                sqlstate: "42P15".into(),
                message: alloc::format!(
                    "CREATE specifies a schema ({written}) different from the one being created ({schema})"
                ),
            });
        }
    } else {
        *name = alloc::format!("{schema}{SEP}{name}");
        *qualified = true;
    }
    Ok(())
}
