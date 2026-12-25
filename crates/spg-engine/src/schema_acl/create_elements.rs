//! Declarations within CREATE SCHEMA.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{CreateSchemaElement, Statement};
use spg_sql::namespace::{SEP, schema_of};

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    pub(super) fn check_schema_element_options(
        elements: &[CreateSchemaElement],
        has_authorization: bool,
        if_not_exists: bool,
    ) -> Result<(), EngineError> {
        let message = match (elements.is_empty(), if_not_exists, has_authorization) {
            (false, true, _) => "CREATE SCHEMA IF NOT EXISTS cannot include schema elements",
            (false, false, true) => "CREATE SCHEMA declarations require a plain schema name",
            _ => return Ok(()),
        };
        Err(EngineError::Raised {
            sqlstate: "0A000".into(),
            message: message.into(),
        })
    }

    pub(super) fn create_schema_elements(
        &mut self,
        schema: &str,
        elements: Vec<CreateSchemaElement>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let mut path = self.active_catalog().effective_search_path();
        path.insert(0, schema.into());

        #[cfg(feature = "std")]
        {
            spg_storage::name_context::with_search_path(path, || {
                self.run_schema_elements(schema, elements, cancel)
            })
        }
        #[cfg(not(feature = "std"))]
        {
            let original = self.active_catalog().effective_search_path();
            self.active_catalog_mut().set_search_path(path);
            let result = self.run_schema_elements(schema, elements, cancel);
            self.active_catalog_mut().set_search_path(original);
            result
        }
    }

    fn run_schema_elements(
        &mut self,
        schema: &str,
        elements: Vec<CreateSchemaElement>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let mut views = Vec::new();
        let mut indexes = Vec::new();
        for element in elements {
            match element {
                CreateSchemaElement::Table(mut table) => {
                    qualify_schema_element(schema, &mut table.name, &mut table.name_qualified)?;
                    if table.temporary {
                        return Err(EngineError::At {
                            token: table.name_token,
                            inner: Box::new(temporary_schema_element()),
                        });
                    }
                    self.run_schema_element(Statement::CreateTable(*table), cancel)?;
                }
                CreateSchemaElement::View(mut view) => {
                    qualify_schema_element(schema, &mut view.name, &mut view.name_qualified)?;
                    views.push(view);
                }
                CreateSchemaElement::Index(mut index) => {
                    qualify_schema_element(schema, &mut index.table, &mut index.table_qualified)?;
                    indexes.push(index);
                }
            }
        }
        // views can read preceding views and any declared table; indexes come last
        for view in views {
            if view.temporary {
                return Err(temporary_schema_element());
            }
            self.run_schema_element(Statement::CreateView(*view), cancel)?;
        }
        for index in indexes {
            if index.concurrently {
                return Err(EngineError::Raised {
                    sqlstate: "25001".into(),
                    message: "CREATE INDEX CONCURRENTLY cannot be executed from a function".into(),
                });
            }
            self.run_schema_element(Statement::CreateIndex(*index), cancel)?;
        }
        Ok(())
    }

    fn run_schema_element(
        &mut self,
        mut stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        // a view may read what the elements before it made
        self.refuse_duplicate_names(&stmt)?;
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

fn temporary_schema_element() -> EngineError {
    EngineError::Raised {
        sqlstate: "42P16".into(),
        message: "cannot create temporary relation in non-temporary schema".into(),
    }
}
