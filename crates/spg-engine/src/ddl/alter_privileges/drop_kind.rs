//! `DROP {TABLE | VIEW | MATERIALIZED VIEW | SEQUENCE | INDEX}` refuses a
//! relation of another kind (42809) before it drops anything, `IF EXISTS`
//! or not, and names the statement that removes it, as PostgreSQL 18.6
//! does.

use alloc::boxed::Box;
use alloc::format;

use spg_sql::ast::Statement;
use spg_sql::namespace::bare_of;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn drop_kind_gate(&self, stmt: &Statement) -> Result<(), EngineError> {
        if self.sess().speaks_mysql {
            return Ok(());
        }
        let (want, names) = match stmt {
            Statement::DropTable { names, .. } => ("table", names.as_slice()),
            Statement::DropView { names, .. } => ("view", names.as_slice()),
            Statement::DropMaterializedView { names, .. } => {
                ("materialized view", names.as_slice())
            }
            Statement::DropSequence { names, .. } => ("sequence", names.as_slice()),
            Statement::DropIndexes { names, .. } => ("index", names.as_slice()),
            Statement::DropIndex {
                name, table: None, ..
            } => ("index", core::slice::from_ref(name)),
            _ => return Ok(()),
        };
        for name in names {
            match self.drop_kind_reached(name) {
                Some(found) if found != want => return Err(wrong_kind(name, want, found)),
                _ => {}
            }
        }
        Ok(())
    }

    /// What kind of relation `name` reaches, an index among them.
    fn drop_kind_reached(&self, name: &str) -> Option<&'static str> {
        self.kind_reached(name).or_else(|| {
            let cat = self.active_catalog();
            let found = if spg_sql::namespace::is_qualified(name) {
                crate::system_catalog::index_for_key(cat, name).is_some()
            } else {
                let path = cat.effective_search_path();
                path.iter().any(|s| {
                    let key = spg_sql::namespace::qualified_key(s, name);
                    crate::system_catalog::index_for_key(cat, &key).is_some()
                })
            };
            found.then_some("index")
        })
    }
}

fn wrong_kind(name: &str, want: &str, found: &str) -> EngineError {
    let a = |kind: &str| if kind == "index" { "an" } else { "a" };
    EngineError::Hinted {
        hint: format!(
            "HINT:  Use DROP {} to remove {} {found}.",
            found.to_ascii_uppercase(),
            a(found)
        ),
        inner: Box::new(EngineError::Raised {
            sqlstate: "42809".into(),
            message: format!("\"{}\" is not {} {want}", bare_of(name), a(want)),
        }),
    }
}
