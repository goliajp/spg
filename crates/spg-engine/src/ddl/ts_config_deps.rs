//! What depends on a text search configuration: an expression index or a
//! view that names the configuration by a constant, which follows the
//! configuration's renames and moves.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::namespace::{display_key, sibling_key, split_key};

use super::ts_config_binding::{each_in_expr, each_in_select, key_in, qualified, written};
use super::ts_configs::Found;
use crate::{Engine, EngineError};

/// Something that reads a configuration.
enum Reader {
    Index { table: String, name: String },
    View { key: String, materialized: bool },
}

impl Reader {
    fn kind(&self) -> &'static str {
        match self {
            Self::Index { .. } => "index",
            Self::View {
                materialized: true, ..
            } => "materialized view",
            Self::View { .. } => "view",
        }
    }

    fn shown(&self) -> String {
        match self {
            Self::Index { table, name } => display_key(&sibling_key(table, name)),
            Self::View { key, .. } => display_key(key),
        }
    }
}

impl Engine {
    /// Refuse to drop a configuration something reads, or with CASCADE
    /// drop those.
    pub(super) fn drop_ts_config_dependents(
        &mut self,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let readers = self.ts_config_readers(key);
        if readers.is_empty() {
            return Ok(());
        }
        let listed: Vec<(&'static str, String)> =
            readers.iter().map(|r| (r.kind(), r.shown())).collect();
        if !cascade {
            let shown = self.ts_config_shown(key);
            let detail: Vec<String> = listed
                .iter()
                .map(|(kind, name)| {
                    format!("{kind} {name} depends on text search configuration {shown}")
                })
                .collect();
            return Err(EngineError::Unsupported(format!(
                "cannot drop text search configuration {shown} because other objects depend on \
                 it\nDETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        let mut bodies = None;
        for reader in readers {
            match reader {
                Reader::Index { table, name } => {
                    let name = sibling_key(&table, &name);
                    self.exec_drop_index(name, true, None)?;
                }
                Reader::View {
                    key,
                    materialized: true,
                } => {
                    self.exec_drop_materialized_view(&[key], true)?;
                }
                Reader::View { key, .. } => {
                    self.drop_views(&[key], true, true, &mut bodies)?;
                }
            }
        }
        Ok(())
    }

    fn ts_config_readers(&self, key: &str) -> Vec<Reader> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        for t in (cat.iter_tables()).filter(|t| cat.in_current_database(&t.schema().name)) {
            for idx in t.indices() {
                let reads = idx
                    .expression
                    .iter()
                    .chain(idx.extra_expressions.iter().flatten())
                    .filter_map(|src| spg_sql::parser::parse_expression(src).ok())
                    .any(|mut e| {
                        let mut hit = false;
                        each_in_expr(&mut e, |c| hit |= self.names(c, key));
                        hit
                    });
                if reads {
                    let table = t.schema().name.clone();
                    out.push(Reader::Index {
                        table,
                        name: idx.name.clone(),
                    });
                }
            }
        }
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, false));
        let matviews = cat.materialized_views().iter().map(|(k, b)| (k, b, true));
        let here = views
            .chain(matviews)
            .filter(|(k, ..)| cat.in_current_database(k));
        for (view, body, materialized) in here {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                continue;
            };
            let mut hit = false;
            each_in_select(&mut sel, |c| hit |= self.names(c, key));
            if hit {
                out.push(Reader::View {
                    key: view.clone(),
                    materialized,
                });
            }
        }
        // made first, listed first, as PostgreSQL lists dependents
        out.sort_by_key(|r| {
            let key = match r {
                Reader::Index { table, name } => sibling_key(table, name),
                Reader::View { key, .. } => key.clone(),
            };
            crate::system_catalog::relation_oid(cat, &key)
        });
        out
    }

    fn names(&self, constant: &str, key: &str) -> bool {
        matches!(self.config_named_by(constant), Some(Found::User(k)) if k == key)
    }

    /// After configuration `old` became `new`, have every view, materialized
    /// view and index expression bound to it name `new`.
    pub(super) fn rebind_ts_config_refs(&mut self, old: &str, new: &str) {
        let cat = self.active_catalog();
        let (schema, bare) = split_key(new);
        let to = written(schema, bare);
        let rebind = |c: &mut String, hit: &mut bool| {
            if let Some((s, b)) = qualified(c)
                && key_in(cat, &s, &b) == old
            {
                c.clone_from(&to);
                *hit = true;
            }
        };
        let body = |text: &str| -> Option<String> {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(text)
            else {
                return None;
            };
            let mut hit = false;
            each_in_select(&mut sel, |c| rebind(c, &mut hit));
            hit.then(|| format!("{}", Statement::Select(sel)))
        };
        let expr = |text: &str| -> Option<String> {
            let mut e = spg_sql::parser::parse_expression(text).ok()?;
            let mut hit = false;
            each_in_expr(&mut e, |c| rebind(c, &mut hit));
            hit.then(|| format!("{e}"))
        };
        let views: Vec<(String, String)> = cat
            .views_all()
            .iter()
            .filter(|(k, _)| cat.in_current_database(k))
            .filter_map(|(k, d)| Some((k.clone(), body(&d.body)?)))
            .collect();
        let matviews: Vec<(String, String)> = cat
            .materialized_views()
            .iter()
            .filter(|(k, _)| cat.in_current_database(k))
            .filter_map(|(k, b)| Some((k.clone(), body(b)?)))
            .collect();
        let mut indexes: Vec<(String, usize, Option<String>, Vec<Option<String>>)> = Vec::new();
        for t in (cat.iter_tables()).filter(|t| cat.in_current_database(&t.schema().name)) {
            for (i, idx) in t.indices().iter().enumerate() {
                let lead = idx.expression.as_deref().and_then(expr);
                let extra: Vec<Option<String>> = idx
                    .extra_expressions
                    .iter()
                    .map(|p| p.as_deref().and_then(expr))
                    .collect();
                if lead.is_some() || extra.iter().any(Option::is_some) {
                    indexes.push((t.schema().name.clone(), i, lead, extra));
                }
            }
        }
        let cat = self.active_catalog_mut();
        for (name, b) in views {
            cat.set_view_body(&name, b);
        }
        for (name, b) in matviews {
            cat.set_materialized_view_body(&name, b);
        }
        for (table, i, lead, extra) in indexes {
            let Some(t) = cat.get_mut(&table) else {
                continue;
            };
            let idx = &mut t.indices_mut()[i];
            if lead.is_some() {
                idx.expression = lead;
            }
            for (slot, e) in idx.extra_expressions.iter_mut().zip(extra) {
                if e.is_some() {
                    *slot = e;
                }
            }
        }
    }
}
