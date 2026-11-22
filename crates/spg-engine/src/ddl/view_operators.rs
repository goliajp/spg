//! A view binds the user operators it uses when it is made, as PostgreSQL
//! 18.6 does: the operator keeps its schema, follows `ALTER OPERATOR … SET
//! SCHEMA`, holds off `DROP OPERATOR`, and is written `OPERATOR(s.op)`
//! where the search path does not reach it by its bare symbol.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement, Statement};
use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of, written_key};
use spg_storage::{Catalog, OperatorKey};

use super::view_routines::each_node;
use crate::{Engine, EngineError};

/// The one schema the operators a bare symbol reaches are in; `None` when
/// it reaches none, or operators of several schemas, which only the
/// operand types would choose between.
fn reached_schema(cat: &Catalog, symbol: &str) -> Option<String> {
    let found = cat.operators_named(symbol);
    let first = schema_of(&found.first()?.0.0);
    found
        .iter()
        .all(|((k, ..), _)| schema_of(k) == first)
        .then(|| String::from(first))
}

/// The operator name key a bound `name` stands for.
fn key_of(name: &str) -> String {
    qualified_key(schema_of(name), bare_of(name))
}

/// Bind each bare user operator of a view body being stored, and each
/// built-in spelling (`r -> 7`) a user operator answers over the columns
/// of the body's FROM tables.
pub(crate) fn bind_operators(s: &mut SelectStatement, cat: &Catalog) {
    let cols = from_table_columns(s, cat);
    let ctx = crate::eval::EvalContext::new(&cols, None).with_catalog(cat);
    each_node(s, &mut |n| {
        claimed_spelling(n, cat, &ctx);
        bind_node(n, cat);
    });
}

/// The columns of the tables `s`'s FROM names directly.
fn from_table_columns(s: &SelectStatement, cat: &Catalog) -> Vec<spg_storage::ColumnSchema> {
    let Some(from) = &s.from else {
        return Vec::new();
    };
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items
        .filter(|t| t.lateral_subquery.is_none())
        .filter_map(|t| cat.get(&t.name))
        .flat_map(|t| t.schema().columns.clone())
        .collect()
}

/// A built-in operator's spelling a user operator answers, as that operator.
fn claimed_spelling(n: &mut Expr, cat: &Catalog, ctx: &crate::eval::EvalContext<'_>) {
    let Expr::Binary { lhs, op, rhs } = n else {
        return;
    };
    if !crate::user_operators::builtin_named::binary_claimed(*op, lhs, rhs, ctx) {
        return;
    }
    let Some(sym) = crate::user_operators::builtin_named::binary_symbol(*op) else {
        return;
    };
    let Some(schema) = reached_schema(cat, &sym) else {
        return;
    };
    *n = Expr::UserOperator {
        name: written_key(&qualified_key(&schema, &sym)),
        left: Some(lhs.clone()),
        right: rhs.clone(),
    };
}

/// Bind `n` when it is a bare user operator.
pub(super) fn bind_node(n: &mut Expr, cat: &Catalog) {
    if let Expr::UserOperator { name, .. } = n
        && !is_qualified(name)
        && let Some(schema) = reached_schema(cat, name)
    {
        *name = written_key(&qualified_key(&schema, name));
    }
}

/// Write each bound operator of a view body bare where `cat`'s search path
/// reaches it by its symbol.
pub(crate) fn write_operators_for_path(s: &mut SelectStatement, cat: &Catalog) {
    each_node(s, &mut |n| write_node(n, cat));
}

/// Write `n` bare when it is a bound operator `cat`'s path reaches.
pub(super) fn write_node(n: &mut Expr, cat: &Catalog) {
    if let Expr::UserOperator { name, .. } = n
        && is_qualified(name)
        && reached_schema(cat, bare_of(name)).as_deref() == Some(schema_of(name))
    {
        *name = String::from(bare_of(name));
    }
}

impl Engine {
    /// The views and materialized views using operators named `key`, with
    /// each body rewritten to name `to` instead when given.
    pub(crate) fn views_using_operator(
        &self,
        key: &str,
        to: Option<&str>,
    ) -> Vec<(String, String, bool)> {
        let cat = self.active_catalog();
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, false));
        let matviews = cat.materialized_views().iter().map(|(k, b)| (k, b, true));
        let mut out = Vec::new();
        // a body names the operator without its database: only this one's views
        let local = key_of(key);
        for (view, body, materialized) in views.chain(matviews) {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_statement(body) else {
                continue;
            };
            if !cat.in_current_database(view) {
                continue;
            }
            let mut hit = false;
            each_node(&mut sel, &mut |n| {
                if let Expr::UserOperator { name, .. } = n
                    && is_qualified(name)
                    && key_of(name) == local
                {
                    hit = true;
                    if let Some(to) = to {
                        *name = written_key(to);
                    }
                }
            });
            if hit {
                let body = alloc::format!("{}", Statement::Select(sel));
                out.push((view.clone(), body, materialized));
            }
        }
        out.sort_by_key(|(v, ..)| crate::system_catalog::relation_oid(cat, v));
        out
    }

    /// Refuse to drop operator `key` while a view uses it, or under CASCADE
    /// drop those views. A view names the operator by its symbol, so only
    /// the symbol's last operator in its schema settles which views use it.
    pub(crate) fn drop_operator_dependents(
        &mut self,
        key: &OperatorKey,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let same_name = cat
            .operators_named(&written_key(&key.0))
            .iter()
            .filter(|((k, ..), _)| *k == key.0)
            .count();
        if same_name > 1 {
            return Ok(());
        }
        let views = self.views_using_operator(&key.0, None);
        if views.is_empty() {
            return Ok(());
        }
        let shown = crate::user_operators::signature(cat, key);
        let kind = |m: bool| if m { "materialized view" } else { "view" };
        let listed: Vec<(&'static str, String)> = views
            .iter()
            .map(|(v, _, m)| (kind(*m), spg_sql::namespace::display_key(v)))
            .collect();
        if !cascade {
            let detail: Vec<String> = listed
                .iter()
                .map(|(k, v)| alloc::format!("{k} {v} depends on operator {shown}"))
                .collect();
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop operator {shown} because other objects depend on it\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        for (view, _, materialized) in views {
            if materialized {
                self.exec_drop_materialized_view(&[view], true)?;
            } else {
                self.exec_drop_view(&[view], true, true)?;
            }
        }
        Ok(())
    }
}
