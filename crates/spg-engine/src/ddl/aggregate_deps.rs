//! What depends on an aggregate made here, and what it depends on: a view
//! that calls it, the functions it folds through, its schema.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Statement};
use spg_sql::namespace::display_key;

use crate::{Engine, EngineError};

impl Engine {
    /// How a message names aggregate `key`: `s1.agg(integer)`.
    pub(crate) fn aggregate_shown(&self, key: &str) -> String {
        let def = self
            .active_catalog()
            .aggregate(key)
            .expect("an aggregate key");
        format!(
            "{}({})",
            display_key(&def.name),
            crate::system_catalog::canonical_arg_types(&def.args_repr)
        )
    }

    /// Refuse to drop aggregate `key` while a view calls it, or with
    /// CASCADE drop those views.
    pub(super) fn drop_aggregate_readers(
        &mut self,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let views = self.views_calling_aggregate(key);
        if views.is_empty() {
            return Ok(());
        }
        let listed: Vec<(&'static str, String)> = views
            .iter()
            .map(|(kind, v)| (*kind, display_key(v)))
            .collect();
        let shown = self.aggregate_shown(key);
        if !cascade {
            let detail: Vec<String> = listed
                .iter()
                .map(|(kind, v)| format!("{kind} {v} depends on function {shown}"))
                .collect();
            return Err(EngineError::Unsupported(format!(
                "cannot drop function {shown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        for (kind, view) in views {
            if kind == "materialized view" {
                self.exec_drop_materialized_view(&[view], true)?;
            } else {
                self.exec_drop_view(&[view], true, true)?;
            }
        }
        Ok(())
    }

    /// Drop the views calling aggregate `key`, then it, saying nothing:
    /// the caller has listed them.
    pub(crate) fn drop_aggregate_quietly(&mut self, key: &str) -> Result<(), EngineError> {
        for (kind, view) in self.views_calling_aggregate(key) {
            if kind == "materialized view" {
                self.exec_drop_materialized_view(&[view], true)?;
            } else {
                self.exec_drop_view(&[view], true, true)?;
            }
        }
        self.active_catalog_mut().drop_aggregate(key);
        Ok(())
    }

    pub(crate) fn views_calling_aggregate(&self, key: &str) -> Vec<(&'static str, String)> {
        let cat = self.active_catalog();
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, "view"));
        let matviews = cat
            .materialized_views()
            .iter()
            .map(|(k, b)| (k, b, "materialized view"));
        let mut out = Vec::new();
        for (view, body, kind) in views.chain(matviews) {
            let Ok(Statement::Select(sel)) = spg_sql::parser::parse_statement(body) else {
                continue;
            };
            let mut hit = false;
            crate::describe::walk_select(&sel, &mut |e| {
                if let Expr::FunctionCall { name, args, .. } = e {
                    hit |= cat
                        .aggregates_on_path(&name.to_ascii_lowercase())
                        .into_iter()
                        .find(|a| {
                            spg_storage::signature::identity_types(&a.args_repr).len() == args.len()
                        })
                        .is_some_and(|a| a.key() == key);
                }
            });
            if hit {
                out.push((kind, view.clone()));
            }
        }
        out.sort_by_key(|(_, v)| crate::eval::regclass_name_to_oid(cat, v));
        out
    }

    /// The aggregates that fold through function `fkey`, oldest first.
    pub(crate) fn aggregates_using(&self, fkey: &str) -> Vec<String> {
        let cat = self.active_catalog();
        let mut keys: Vec<String> = cat
            .aggregates()
            .filter(|a| a.sfunc == fkey || a.finalfunc.as_deref() == Some(fkey))
            .map(spg_storage::AggregateDef::key)
            .collect();
        keys.sort_by_key(|k| cat.oid_of(spg_storage::OidClass::Function, k));
        keys
    }

    /// The aggregates in `schema`, marked for `DROP SCHEMA`'s listing.
    pub(crate) fn aggregates_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        self.active_catalog()
            .aggregates()
            .filter(|a| {
                spg_sql::namespace::is_qualified(&a.name)
                    && self.active_catalog().in_schema_here(&a.name, schema)
            })
            .map(|a| {
                let key = a.key();
                let shown = self.aggregate_shown(&key);
                (
                    format!("{}{key}", super::drop_schema::AGGREGATE_MARK),
                    shown,
                )
            })
            .collect()
    }

    /// `DROP FUNCTION` naming an aggregate: PostgreSQL points at DROP
    /// AGGREGATE.
    pub(crate) fn refuse_aggregate_as_function(
        &self,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<(), EngineError> {
        let found = match args {
            // a signature that names nothing is the function path's to refuse
            Some(types) => self.aggregate_key(name, types).ok().flatten().is_some(),
            None => {
                let cat = self.active_catalog();
                cat.functions_on_path(name).is_empty() && !cat.aggregates_on_path(name).is_empty()
            }
        };
        if !found {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "\"{}\" is an aggregate function\nHINT:  Use DROP AGGREGATE to drop aggregate \
             functions.",
            spg_sql::namespace::bare_of(name)
        )))
    }

    /// Refuse to drop function `key` while an aggregate folds through it,
    /// or with CASCADE drop those aggregates (and what reads them).
    pub(crate) fn drop_aggregates_using(
        &mut self,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let aggs = self.aggregates_using(key);
        if aggs.is_empty() {
            return Ok(());
        }
        let f = self
            .active_catalog()
            .functions()
            .get(key)
            .expect("a function key");
        let fshown = alloc::format!(
            "{}({})",
            spg_sql::namespace::display_key(&f.name),
            crate::system_catalog::canonical_arg_types(&f.args_repr)
        );
        // each aggregate, then what reads it
        let (mut listed, mut detail) = (Vec::new(), Vec::new());
        for a in &aggs {
            let ashown = self.aggregate_shown(a);
            detail.push(alloc::format!(
                "function {ashown} depends on function {fshown}"
            ));
            listed.push(("function", ashown.clone()));
            for (kind, v) in self.views_calling_aggregate(a) {
                let v = spg_sql::namespace::display_key(&v);
                detail.push(alloc::format!("{kind} {v} depends on function {ashown}"));
                listed.push((kind, v));
            }
        }
        if !cascade {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop function {fshown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        for a in aggs {
            self.drop_aggregate_quietly(&a)?;
        }
        Ok(())
    }
}
