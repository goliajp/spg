//! DROP TABLE of one table or several, with what depends on them: their
//! partitions, which go along; their inheritance children, the views over
//! them, the foreign keys that point at them and the uses of their row
//! types, which hold them back unless CASCADE takes them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::function_deps::FunctionDeps;
use super::mysql_drop::Dropped;
use super::shown_relation;
use crate::{Engine, EngineError, QueryResult};

/// An object that depends on a table being dropped.
enum Dependent {
    Table(String),
    View(String),
    /// the child table and the constraint
    Key(String, String),
    /// a routine whose SQL-standard body reads it, and how it is named
    Routine(String, String),
}

/// What a DROP TABLE finds.
#[derive(Default)]
struct Found {
    /// the tables that go
    tables: Vec<String>,
    /// the views that go, one over a view before it
    views: Vec<String>,
    walked: Vec<String>,
    /// the child tables and names of the keys that go
    keys: Vec<(String, String)>,
    /// the routines that go, how a line names each, and what depends on it
    routines: Vec<(String, String, FunctionDeps)>,
    /// each dependent, and the object it depends on
    told: Vec<(String, String)>,
}

impl Engine {
    /// v7.14.0 — DROP TABLE handler (pg_dump / mysqldump preamble).
    pub(crate) fn exec_drop_table(
        &mut self,
        names: Vec<String>,
        temporary: bool,
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        // every name is looked up before anything is refused or dropped
        let mut named: Vec<String> = Vec::new();
        let names = match temporary {
            _ if !self.sess().speaks_mysql => names,
            true => self.mysql_dropped(&names, Dropped::Temporary, if_exists)?,
            false => self.mysql_dropped(&names, Dropped::Table, if_exists)?,
        };
        for name in &names {
            match self
                .active_catalog()
                .get(name)
                .map(|t| t.schema().name.clone())
            {
                Some(key) => named.push(key),
                None => self.drop_target_missing("table", name, if_exists)?,
            }
        }
        if named.is_empty() {
            return Ok(self.dropped());
        }
        let found = self.drop_closure(&named);
        let mut type_uses = Vec::new();
        for key in &found.tables {
            type_uses.extend(self.type_use_lines(key, &found.tables));
        }
        let held_back = !found.told.is_empty() || !type_uses.is_empty();
        if held_back && !cascade {
            let what = match named.as_slice() {
                [one] => format!("table {}", shown_relation(self.active_catalog(), one)),
                _ => String::from("desired object(s)"),
            };
            let them = if named.len() == 1 { "it" } else { "them" };
            let told = found
                .told
                .iter()
                .map(|(d, on)| format!("{d} depends on {on}"));
            let lines: Vec<String> = type_uses.into_iter().chain(told).collect();
            return Err(EngineError::Unsupported(format!(
                "cannot drop {what} because other objects depend on {them}\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                lines.join("\n")
            )));
        }
        let mut told = Vec::new();
        for key in &found.tables {
            told.extend(self.settle_type_uses_told("table", key, &found.tables, true)?);
        }
        told.extend(found.told.into_iter().map(|(d, _)| d));
        self.notice_dropped(&told);
        for v in &found.views {
            if self.active_catalog().materialized_views().contains_key(v) {
                self.active_catalog_mut().drop_materialized_view_source(v);
                self.active_catalog_mut().drop_table(v);
            } else {
                self.active_catalog_mut().drop_view(v);
            }
        }
        self.remove_foreign_keys(&found.keys);
        for (f, _, deps) in found.routines {
            self.take_routine(&f, deps)?;
        }
        for key in found.tables.iter().rev() {
            self.drop_one_table(key);
        }
        Ok(self.dropped())
    }

    fn dropped(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }

    /// What dropping `named` takes or is held back by.
    fn drop_closure(&self, named: &[String]) -> Found {
        // the tables first: a key between two that go holds neither back
        let mut tables: Vec<String> = Vec::new();
        let mut next: Vec<String> = named.iter().rev().cloned().collect();
        while let Some(key) = next.pop() {
            if tables.contains(&key) {
                continue;
            }
            let children = crate::partition::children_of_parent(self.active_catalog(), &key);
            next.extend(children.into_iter().rev());
            tables.push(key);
        }
        let mut found = Found {
            tables,
            ..Found::default()
        };
        for key in named {
            self.walk_dependents(key, named, &mut found);
        }
        found.told.reverse();
        found.told = self.with_routine_dependents(found.told, &mut found.routines);
        found
    }

    /// The dependents of relation `key`, the last made first, each after
    /// its own.
    fn walk_dependents(&self, key: &str, named: &[String], found: &mut Found) {
        let cat = self.active_catalog();
        let on = match cat.get_by_key(key) {
            Some(_) if cat.materialized_views().contains_key(key) => "materialized view",
            Some(_) => "table",
            None => "view",
        };
        let on = format!("{on} {}", shown_relation(cat, key));
        let is_table = cat.get_by_key(key).is_some();
        let mut direct: Vec<(Option<i64>, Dependent)> = Vec::new();
        let oid = |k: &str| crate::system_catalog::relation_oid(cat, k);
        for (view, of) in self.dependent_views(key) {
            if of.eq_ignore_ascii_case(key) {
                direct.push((oid(&view), Dependent::View(view)));
            }
        }
        if is_table {
            for child in crate::partition::children_of_parent(cat, key) {
                direct.push((oid(&child), Dependent::Table(child)));
            }
            for (child, con) in self.referencing_foreign_keys(key) {
                let at =
                    crate::system_catalog::constraint_oids::table_constraint_oid(cat, &child, &con);
                direct.push((at, Dependent::Key(child, con)));
            }
        }
        for (f, shown) in self.routines_reading(key) {
            let at = cat
                .oid_of(spg_storage::OidClass::Function, &f)
                .map(i64::from);
            direct.push((at, Dependent::Routine(f, shown)));
        }
        direct.sort_by_key(|(at, _)| core::cmp::Reverse(*at));
        let partitioned = crate::partition::is_partition_parent(cat, key);
        for (_, dependent) in direct {
            match dependent {
                Dependent::Table(child) => {
                    if named.contains(&child) || found.walked.contains(&child) {
                        continue;
                    }
                    found.walked.push(child.clone());
                    self.walk_dependents(&child, named, found);
                    if !partitioned {
                        let shown = format!("table {}", shown_relation(cat, &child));
                        found.told.push((shown, on.clone()));
                    }
                }
                Dependent::View(view) => {
                    if found.walked.contains(&view) {
                        continue;
                    }
                    found.walked.push(view.clone());
                    self.walk_dependents(&view, named, found);
                    let kind = if cat.materialized_views().contains_key(&view) {
                        "materialized view"
                    } else {
                        "view"
                    };
                    let shown = format!("{kind} {}", shown_relation(cat, &view));
                    found.told.push((shown, on.clone()));
                    found.views.push(view);
                }
                Dependent::Key(child, con) => {
                    if found.tables.contains(&child)
                        || found
                            .keys
                            .iter()
                            .any(|(table, name)| *table == child && *name == con)
                    {
                        continue;
                    }
                    let table = shown_relation(cat, &child);
                    let shown = format!("constraint {con} on table {table}");
                    found.told.push((shown, on.clone()));
                    found.keys.push((child, con));
                }
                Dependent::Routine(f, shown) if !found.routines.iter().any(|(g, ..)| *g == f) => {
                    found.told.push((shown.clone(), on.clone()));
                    found.routines.push((f, shown, FunctionDeps::default()));
                }
                Dependent::Routine(..) => {}
            }
        }
    }

    /// The sequences the columns of table `key` own, or its `column` alone.
    fn sequences_owned_by(&self, key: &str, column: Option<&str>) -> Vec<String> {
        // the owner is recorded as a key, or — from a written `OWNED BY
        // t.col` — as the bare name of a relation in `public`
        let owns = |(table, owner): &(String, String)| {
            (table == key
                || (!spg_sql::namespace::is_qualified(table)
                    && spg_sql::namespace::bare_of(key) == table.as_str()
                    && spg_sql::namespace::schema_of(key) == spg_sql::namespace::PUBLIC))
                && column.is_none_or(|c| c == owner)
        };
        let sequences = self.active_catalog().sequences_all().iter();
        sequences
            .filter(|(_, d)| d.owned_by.as_ref().is_some_and(owns))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Recovery runs the statements that follow as a release before 9.2.0
    /// logged them, or stops doing so.
    pub fn replay_as_older_release(&mut self, on: bool) {
        self.sess_mut().older_release_statement = on;
        crate::replay_mode::set_older_release(on);
    }

    /// A dropped column's sequences go with it, unless something else reads
    /// one. A release before 9.2.0 kept them, and the statements it logged
    /// after such a drop may use them.
    pub(crate) fn drop_column_sequences(&mut self, key: &str, column: &str) {
        if self.sess().older_release_statement {
            return;
        }
        for s in self.sequences_owned_by(key, Some(column)) {
            if self.sequence_dependents(&s).is_empty() {
                self.active_catalog_mut().drop_sequence(&s);
            }
        }
    }

    /// Drop table `key` alone, with the sequences its columns own.
    fn drop_one_table(&mut self, key: &str) {
        let was_temp = self.sess().temp_tables.contains(key);
        if !self.active_catalog_mut().drop_table(key) {
            return;
        }
        for s in self.sequences_owned_by(key, None) {
            self.active_catalog_mut().drop_sequence(&s);
        }
        // a permanent namesake of a TEMPORARY one becomes visible again
        if was_temp {
            self.sess_mut().temp_tables.remove(key);
            self.refresh_temp_prefix();
        }
        self.shared.forget_table_stats(key);
    }
}
