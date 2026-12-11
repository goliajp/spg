//! MySQL 9.7.4 lets DROP TABLE, ALTER TABLE DROP COLUMN and DROP VIEW take
//! what a view reads; the view stays, and a later read or write through it
//! answers 1356. A MySQL session does so for a view a MySQL client made
//! when every view over it was made so too and no routine reads any of
//! them. A view a PostgreSQL client made, or one an image before
//! FILE_VERSION 158 holds, keeps PostgreSQL's refusal in either session,
//! and a PostgreSQL session refuses for every view.

use alloc::string::String;
use alloc::vec::Vec;

use super::body_collations::BodyIndex;
use super::function_deps::Dependent as Reached;
use crate::Engine;

impl Engine {
    /// Whether this session's DDL may leave view `key` reading what is gone
    /// instead of being held back by it.
    pub(crate) fn mysql_may_break(&self, key: &str, bodies: &BodyIndex) -> bool {
        if !self.sess().speaks_mysql {
            return false;
        }
        let cat = self.active_catalog();
        let made = |k: &str| cat.views_all().get(k).is_some_and(|v| v.mysql_made);
        let over = self.dependent_views(key).into_iter().map(|(v, _)| v);
        let all: Vec<String> = core::iter::once(String::from(key)).chain(over).collect();
        all.iter()
            .all(|k| made(k) && self.routines_on_relation(k, bodies).is_empty())
    }

    /// What depends on relation `key` directly and holds back its drop.
    pub(crate) fn relation_holding(
        &self,
        key: &str,
        bodies: &BodyIndex,
    ) -> Vec<(Option<i64>, Reached)> {
        let mut direct = self.relation_direct(key, bodies);
        direct
            .retain(|(_, d)| !matches!(d, Reached::Relation(v) if self.mysql_may_break(v, bodies)));
        direct
    }

    /// The views reading column `column` of `tbl` that hold back its drop.
    pub(crate) fn column_readers_holding(
        &self,
        tbl: &str,
        column: &str,
    ) -> Vec<(&'static str, String)> {
        let mut readers = self.views_reading(tbl, column);
        if self.sess().speaks_mysql && !readers.is_empty() {
            let bodies = BodyIndex::of(self.active_catalog());
            readers.retain(|(_, v)| !self.mysql_may_break(v, &bodies));
        }
        readers
    }
}
