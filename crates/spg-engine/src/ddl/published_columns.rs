//! A column a publication names in a table's column list or row filter:
//! dropping it is refused unless CASCADE takes the table out of the
//! publication, changing its type is refused, and a rename is followed.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_sql::namespace::relname;

use crate::{Engine, EngineError};

/// Whether the row filter `src` reads column `column`.
fn filter_reads(src: &str, column: &str) -> bool {
    let Ok(mut e) = spg_sql::parser::parse_expression(src) else {
        return false;
    };
    let mut found = false;
    let _ = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            if let Expr::Column(c) = node {
                found |= c.name == column;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

impl Engine {
    /// The publications whose entry for table `key` names `column`.
    fn publications_naming(&self, key: &str, column: &str) -> Vec<String> {
        self.publications()
            .iter()
            .filter(|p| {
                p.tables.iter().any(|t| {
                    t.table == key
                        && (t
                            .columns
                            .as_ref()
                            .is_some_and(|c| c.iter().any(|c| c == column))
                            || t.filter.as_deref().is_some_and(|f| filter_reads(f, column)))
                })
            })
            .map(|p| p.name.clone())
            .collect()
    }

    /// Before `DROP COLUMN column` of table `key`.
    pub(super) fn settle_published_column(
        &mut self,
        key: &str,
        column: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let naming = self.publications_naming(key, column);
        if naming.is_empty() {
            return Ok(());
        }
        let table = relname(key);
        if !cascade {
            let detail: Vec<String> = naming
                .iter()
                .map(|p| {
                    alloc::format!(
                        "publication of table {table} in publication {p} depends on column \
                         {column} of table {table}"
                    )
                })
                .collect();
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop column {column} of table {table} because other objects depend on \
                 it\nDETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        let cascaded: Vec<(&'static str, String)> = naming
            .iter()
            .map(|p| {
                (
                    "publication of table",
                    alloc::format!("{table} in publication {p}"),
                )
            })
            .collect();
        self.notice_cascade(&cascaded);
        for name in naming {
            if let Some(mut def) = self.publication(&name).cloned() {
                def.tables.retain(|t| t.table != key);
                self.active_catalog_mut().set_publication(def);
            }
        }
        Ok(())
    }

    /// Before `ALTER COLUMN column TYPE` of table `tbl`.
    pub(crate) fn refuse_published_column_type(
        &self,
        tbl: &str,
        column: &str,
    ) -> Result<(), EngineError> {
        let Some(key) = self
            .active_catalog()
            .get(tbl)
            .map(|t| t.schema().name.clone())
        else {
            return Ok(());
        };
        match self.publications_naming(&key, column).first() {
            None => Ok(()),
            Some(p) => Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: alloc::format!(
                    "cannot alter type of a column used by a publication WHERE clause\n\
                     DETAIL:  publication of table {} in publication {p} depends on column \
                     \"{column}\"",
                    relname(&key)
                ),
            }),
        }
    }

    /// After `RENAME COLUMN old TO new` of table `key`.
    pub(super) fn rename_published_column(
        &mut self,
        key: &str,
        old: &str,
        new: &str,
    ) -> Result<(), EngineError> {
        for name in self.publications_naming(key, old) {
            let Some(mut def) = self.publication(&name).cloned() else {
                continue;
            };
            for t in def.tables.iter_mut().filter(|t| t.table == key) {
                for c in t.columns.iter_mut().flatten().filter(|c| *c == old) {
                    *c = String::from(new);
                }
                if let Some(f) = &t.filter {
                    t.filter = Some(crate::substitute::rewrite_column_in_source(f, old, new)?);
                }
            }
            self.active_catalog_mut().set_publication(def);
        }
        Ok(())
    }
}
