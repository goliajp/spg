//! A statement whose FROM holds a derived table (a subquery, `VALUES`, a
//! function) still refuses a qualifier that names none of its FROM items.
//! The column check that reads the catalog cannot see such an item's
//! columns, and the row-time lookup falls back to the bare column name, so
//! `… FROM (SELECT * FROM lj) x WHERE lj.id = 1` read `x.id`.
//!
//! When every derived item's output names are knowable without running it,
//! the column check reads them instead, so `x.nosuch` is refused before a
//! row is read, as PostgreSQL 18.6 does, empty table or not.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, TableRef};

use crate::eval::EvalError;
use crate::{Engine, EngineError};

/// A FROM item as the column check sees it.
pub(crate) enum Source<'a> {
    Table(&'a spg_storage::Table),
    Derived(Vec<String>),
}

impl Engine {
    pub(crate) fn source_has(&self, src: &Source<'_>, name: &str) -> bool {
        match src {
            Source::Table(t) => t
                .schema()
                .columns
                .iter()
                .any(|c| self.col_name_eq(&c.name, name)),
            Source::Derived(cols) => cols.iter().any(|c| self.col_name_eq(c, name)),
        }
    }

    /// The output names of an aliased derived table, its `x(a, b)` list
    /// over the leading ones. `None` when one is not knowable here.
    pub(crate) fn derived_columns(&self, t: &TableRef) -> Option<Vec<String>> {
        t.alias.as_ref()?;
        let inner = t.lateral_subquery.as_deref()?;
        if !inner.ctes.is_empty() || t.with_ordinality {
            return None;
        }
        let mut names = Vec::with_capacity(inner.items.len());
        for item in &inner.items {
            let only = match item {
                // `(f()).*` is one marker item for several columns
                SelectItem::Expr {
                    expr: Expr::FunctionCall { name, .. },
                    ..
                } if name == "__record_expand" => return None,
                SelectItem::Expr { expr, alias } => {
                    names.push(
                        alias
                            .clone()
                            .unwrap_or_else(|| crate::select::default_output_name(expr, false)),
                    );
                    continue;
                }
                SelectItem::Wildcard => None,
                SelectItem::QualifiedWildcard(q) => Some(q),
            };
            let from = inner.from.as_ref()?;
            if from
                .joins
                .iter()
                .any(|j| j.natural || j.using_cols.is_some())
            {
                return None;
            }
            for u in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
                let qual = u.alias.as_deref().unwrap_or(&u.name);
                if only.is_some_and(|o| o != qual) {
                    continue;
                }
                if u.names_a_relation() {
                    let table = self.active_catalog().get_written(&u.name, u.qualified)?;
                    names.extend(table.schema().columns.iter().map(|c| c.name.clone()));
                } else {
                    names.extend(self.derived_columns(u)?);
                }
            }
        }
        if t.unnest_column_aliases.len() > names.len() {
            return None;
        }
        for (n, a) in names.iter_mut().zip(&t.unnest_column_aliases) {
            n.clone_from(a);
        }
        Some(names)
    }
}

pub(crate) fn check(stmt: &SelectStatement) -> Result<(), EngineError> {
    let Some(from) = &stmt.from else {
        return Ok(());
    };
    let mut names: Vec<&str> = Vec::new();
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        match &t.alias {
            Some(a) => names.push(a),
            None if t.names_a_relation() => {
                names.push(&t.name);
                names.push(spg_sql::namespace::bare_of(&t.name));
            }
            // an item named by something this walk does not know
            None => return Ok(()),
        }
    }
    let mut exprs: Vec<&Expr> = stmt
        .items
        .iter()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(stmt.where_.iter().chain(&stmt.having));
    exprs.extend(stmt.group_by.iter().flatten());
    exprs.extend(stmt.order_by.iter().map(|o| &o.expr));
    exprs.extend(from.joins.iter().filter_map(|j| j.on.as_ref()));
    let mut refs = Vec::new();
    for e in exprs {
        crate::select::collect_plain_column_refs(e, &mut refs);
    }
    match refs
        .into_iter()
        .find(|c| c.qualifier.as_deref().is_some_and(|q| !names.contains(&q)))
    {
        Some(c) => Err(EngineError::Eval(EvalError::UnknownQualifier {
            qualifier: c.qualifier.unwrap_or_default(),
            column: c.name,
            token: c.token,
        })),
        None => Ok(()),
    }
}
