//! `DROP SEQUENCE [IF EXISTS] s [, …] [CASCADE | RESTRICT]`, refused while
//! something depends on a sequence, as on PostgreSQL 18.6: a table's or a
//! view's column default that draws from it (a serial column's included)
//! and a view that reads it. CASCADE takes the defaults and the views with
//! it, with PostgreSQL's NOTICE.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::OidClass;

use crate::system_catalog::{nextval_target, relation_oid};
use crate::{Engine, EngineError, QueryResult};

/// What depends on a sequence, in creation order (`order`).
struct Dependent {
    order: (i64, usize),
    what: String,
    on: String,
    then: Then,
}

/// How CASCADE removes a dependent.
enum Then {
    TableDefault { table: String, column: String },
    ViewDefault { oid: u32, at: u16 },
    View(String),
}

/// `key` as a client reads it: bare when the search path reaches it so.
pub(crate) fn shown_relation(cat: &spg_storage::Catalog, key: &str) -> String {
    // the session's temporary namespace leads the path: its relations by name alone
    if spg_sql::namespace::bare_of(key).starts_with(spg_storage::Catalog::TEMP_NAME_MARKER) {
        return String::from(spg_storage::shown_relname(key));
    }
    let (schema, bare) = spg_sql::namespace::split_key(key);
    if cat.path_key(bare).as_deref() == Some(key) {
        return String::from(bare);
    }
    format!("{schema}.{bare}")
}

impl Engine {
    pub(crate) fn exec_drop_sequence(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        // every name is found first, as PostgreSQL resolves them all
        let mut targets: Vec<(String, String)> = Vec::new();
        for name in names {
            self.ensure_implicit_sequence(name);
            let key = self.active_catalog().sequence_key(name);
            if self.active_catalog().sequences_all().contains_key(&key) {
                targets.push((name.clone(), key));
            } else {
                self.drop_target_missing("sequence", name, if_exists)?;
            }
        }
        // reported last target first, each one's dependents oldest first
        let mut found: Vec<Dependent> = Vec::new();
        for (_, key) in targets.iter().rev() {
            let mut deps = self.sequence_dependents(key);
            deps.sort_by_key(|d| d.order);
            found.extend(deps);
        }
        if !found.is_empty() {
            self.settle_sequence_dependents(&targets, found, cascade)?;
        }
        for (name, key) in &targets {
            self.active_catalog_mut().drop_sequence(key);
            if key != name {
                self.sess_mut().temp_sequences.remove(name);
                self.refresh_temp_prefix();
            }
        }
        Ok(QueryResult::CommandOk {
            affected: targets.len(),
            modified_catalog: !targets.is_empty() && self.catalog_change_is_committed(),
        })
    }

    fn settle_sequence_dependents(
        &mut self,
        targets: &[(String, String)],
        found: Vec<Dependent>,
        cascade: bool,
    ) -> Result<(), EngineError> {
        if !cascade {
            let detail: Vec<String> = found
                .iter()
                .map(|d| format!("{} depends on {}", d.what, d.on))
                .collect();
            let head = match targets {
                [(_, key)] => format!(
                    "cannot drop sequence {} because other objects depend on it",
                    shown_relation(self.active_catalog(), key)
                ),
                _ => String::from(
                    "cannot drop desired object(s) because other objects depend on them",
                ),
            };
            return Err(EngineError::Unsupported(format!(
                "{head}\nDETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        match found.as_slice() {
            [one] => self.notice(format!("drop cascades to {}", one.what)),
            _ => {
                let lines: Vec<String> = found
                    .iter()
                    .map(|d| format!("drop cascades to {}", d.what))
                    .collect();
                self.notice(format!(
                    "drop cascades to {} other objects\nDETAIL:  {}",
                    found.len(),
                    lines.join("\n")
                ));
            }
        }
        // a view over a view goes before the view it reads
        for d in found.into_iter().rev() {
            match d.then {
                Then::TableDefault { table, column } => {
                    self.alter_column_drop_default(&table, column)?;
                }
                Then::ViewDefault { oid, at } => {
                    self.active_catalog_mut().set_view_default(oid, at, None);
                }
                Then::View(v) if self.active_catalog().materialized_views().contains_key(&v) => {
                    self.active_catalog_mut().drop_materialized_view_source(&v);
                    self.active_catalog_mut().drop_table(&v);
                }
                Then::View(v) => {
                    self.active_catalog_mut().drop_view(&v);
                }
            }
        }
        Ok(())
    }

    /// The defaults and the views that depend on the sequence `key`.
    fn sequence_dependents(&self, key: &str) -> Vec<Dependent> {
        let cat = self.active_catalog();
        let on = format!("sequence {}", shown_relation(cat, key));
        let mut out = Vec::new();
        for table in cat.table_names() {
            let Some(t) = cat.get_by_key(&table) else {
                continue;
            };
            let oid = relation_oid(cat, &table).unwrap_or(0);
            for (at, col) in t.schema().columns.iter().enumerate() {
                let serial = col.auto_increment
                    && col.identity.is_none()
                    && col.default_text.is_none()
                    && format!("{table}_{}_seq", col.name) == key;
                // the default names the sequence as written; its key carries the database
                let named = (col.default_text.as_deref().and_then(nextval_target))
                    .map(|n| cat.stored_relation_key(&n));
                if !serial && named.as_deref() != Some(key) {
                    continue;
                }
                out.push(Dependent {
                    order: (oid, at),
                    what: format!(
                        "default value for column {} of table {}",
                        col.name,
                        shown_relation(cat, &table)
                    ),
                    on: on.clone(),
                    then: Then::TableDefault {
                        table: table.clone(),
                        column: col.name.clone(),
                    },
                });
            }
        }
        for view in cat.views_all().keys() {
            let Some(oid) = cat.oid_of(OidClass::View, view) else {
                continue;
            };
            let defaults = cat.view_defaults_of(oid);
            let cols = crate::describe::describe_view_key_columns(cat, view);
            for (at, text) in defaults {
                if nextval_target(text)
                    .map(|n| cat.stored_relation_key(&n))
                    .as_deref()
                    != Some(key)
                {
                    continue;
                }
                let column = cols.get(usize::from(*at)).map_or("", |c| c.name.as_str());
                out.push(Dependent {
                    order: (i64::from(oid), usize::from(*at)),
                    what: format!(
                        "default value for column {column} of view {}",
                        shown_relation(cat, view)
                    ),
                    on: on.clone(),
                    then: Then::ViewDefault { oid, at: *at },
                });
            }
        }
        let kind = |v: &str| {
            if cat.materialized_views().contains_key(v) {
                "materialized view"
            } else {
                "view"
            }
        };
        for (view, reads) in self.dependent_views(key) {
            let oid = relation_oid(cat, &view).unwrap_or(0);
            let on = if reads == key {
                on.clone()
            } else {
                format!("{} {}", kind(&reads), shown_relation(cat, &reads))
            };
            out.push(Dependent {
                order: (oid, 0),
                what: format!("{} {}", kind(&view), shown_relation(cat, &view)),
                on,
                then: Then::View(view),
            });
        }
        out
    }
}
