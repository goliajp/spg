//! What depends on a text search configuration: an expression index or a
//! view that calls a text search function with the configuration's name
//! as a constant.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, Statement};
use spg_sql::namespace::{display_key, qualified_key, schema_of};

use super::ts_configs::Found;
use crate::{Engine, EngineError};

/// A function that takes a configuration first, and how many arguments
/// its form with one has.
const TAKES_CONFIG: [(&str, usize); 9] = [
    ("to_tsvector", 2),
    ("to_tsquery", 2),
    ("plainto_tsquery", 2),
    ("phraseto_tsquery", 2),
    ("websearch_to_tsquery", 2),
    ("ts_headline", 3),
    ("json_to_tsvector", 3),
    ("jsonb_to_tsvector", 3),
    ("ts_debug", 2),
];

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
            Self::Index { table, name } => display_key(&qualified_key(schema_of(table), name)),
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
        for reader in readers {
            match reader {
                Reader::Index { table, name } => {
                    let name = qualified_key(schema_of(&table), &name);
                    self.exec_drop_index(name, true, None)?;
                }
                Reader::View {
                    key,
                    materialized: true,
                } => {
                    self.exec_drop_materialized_view(&[key], true)?;
                }
                Reader::View { key, .. } => {
                    self.exec_drop_view(&[key], true, true)?;
                }
            }
        }
        Ok(())
    }

    fn ts_config_readers(&self, key: &str) -> Vec<Reader> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        for t in cat.iter_tables() {
            for idx in t.indices() {
                let reads = idx
                    .expression
                    .iter()
                    .chain(idx.extra_expressions.iter().flatten())
                    .filter_map(|src| spg_sql::parser::parse_expression(src).ok())
                    .any(|e| {
                        let mut hit = false;
                        crate::describe::walk_expr(&e, &mut |e| hit |= self.names_config(e, key));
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
        for (view, body, materialized) in views.chain(matviews) {
            let Ok(Statement::Select(sel)) = spg_sql::parser::parse_statement(body) else {
                continue;
            };
            let mut hit = false;
            crate::describe::walk_select(&sel, &mut |e| hit |= self.names_config(e, key));
            if hit {
                out.push(Reader::View {
                    key: view.clone(),
                    materialized,
                });
            }
        }
        out
    }

    /// `e` calls a text search function with configuration `key` named by
    /// a constant.
    fn names_config(&self, e: &Expr, key: &str) -> bool {
        let Expr::FunctionCall { name, args, .. } = e else {
            return false;
        };
        let takes = TAKES_CONFIG
            .iter()
            .any(|(f, n)| name.eq_ignore_ascii_case(f) && args.len() == *n);
        let mut first = args.first();
        while let Some(Expr::Cast { expr, .. }) = first {
            first = Some(expr);
        }
        let Some(Expr::Literal(Literal::String(written))) = first.filter(|_| takes) else {
            return false;
        };
        let Some((schema, bare)) = crate::fts::split_name(written) else {
            return false;
        };
        let name = match schema {
            Some(s) => format!("{s}{}{bare}", spg_sql::namespace::SEP),
            None => bare,
        };
        matches!(self.find_ts_config(&name), Ok(Some(Found::User(k))) if k == key)
    }
}
