//! MySQL's information_schema lists every database's objects, each under
//! its own database's name (MySQL 9.7: from database `b`, `tables` lists
//! `a.p` as well as `b.t`). Each view is made once per database, from a
//! copy of the catalog whose lookups stay inside that database, and the
//! rows are joined. The views name only what the account may know of, see
//! [`crate::mysql_denial::held`].

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, Row};

use crate::{Engine, EngineError};

type View = (Vec<ColumnSchema>, Vec<Row<'static>>);

impl Engine {
    /// The view `name` as MySQL answers it, for the views that list a
    /// database's objects; `None` for any other.
    pub(crate) fn mysql_meta_view(&self, name: &str) -> Option<Result<View, EngineError>> {
        use crate::system_catalog as sc;
        if !self.sess().speaks_mysql {
            return None;
        }
        let held = self.mysql_held();
        let next_auto = |key: &str| self.mysql_next_auto(key);
        Some(match name {
            "__spg_info_columns" => {
                self.per_database(|c, db| Ok(sc::mysql_info_columns(c, db, &held)))
            }
            "__spg_info_tables" => {
                self.per_database(|c, db| Ok(sc::mysql_info_tables(c, db, &held, &next_auto)))
            }
            "__spg_info_key_column_usage" => {
                self.per_database(|c, db| Ok(sc::mysql_key_column_usage(c, db, &held)))
            }
            "__spg_info_referential_constraints" => {
                self.per_database(|c, db| Ok(sc::mysql_referential_constraints(c, db, &held)))
            }
            "__spg_info_statistics" => {
                self.per_database(|c, db| Ok(self.synth_info_statistics(c, db, &held.tables(c))))
            }
            "__spg_info_table_constraints" => {
                self.per_database(|c, db| Ok(sc::mysql_table_constraints(c, db, &held)))
            }
            "__spg_info_check_constraints" => self.per_database(|c, db| {
                crate::mysql_expr_text::check_constraints_view(c, db, &held.tables(c))
            }),
            _ => return None,
        })
    }

    /// The databases a MySQL session sees, each with the database its
    /// keys carry (`None` for the datadir's own) and its name.
    fn mysql_databases(&self) -> Vec<(Option<String>, String)> {
        let cat = self.active_catalog();
        let created = cat.created_databases();
        let session = self.mysql_schema_name();
        let home = (cat.home_database().map(String::from))
            .or_else(|| (!created.contains(&session)).then_some(session));
        let mut out: Vec<_> = home.map(|h| (None, h)).into_iter().collect();
        out.extend(created.iter().map(|d| (Some(d.clone()), d.clone())));
        out
    }

    fn per_database(
        &self,
        view: impl Fn(&Catalog, &str) -> Result<View, EngineError>,
    ) -> Result<View, EngineError> {
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        for (keyed, name) in self.mysql_databases() {
            let mut cat = self.active_catalog().clone();
            cat.follow_thread_names(false);
            cat.set_database(keyed);
            let (c, r) = view(&cat, &name)?;
            columns = c;
            rows.extend(r);
        }
        Ok((columns, rows))
    }
}
