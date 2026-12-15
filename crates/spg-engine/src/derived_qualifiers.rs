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

mod ordered;

/// A FROM item as the column check sees it.
#[derive(Clone)]
pub(crate) enum Source<'a> {
    Table(&'a spg_storage::Table),
    Derived(Vec<String>),
}

impl Source<'_> {
    pub(crate) fn is_table(&self) -> bool {
        matches!(self, Source::Table(_))
    }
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
    /// over the leading ones. `None` when one is not knowable here; a list
    /// longer than the item is PG's 42P10 whether or not it is read.
    pub(crate) fn derived_columns(&self, t: &TableRef) -> Result<Option<Vec<String>>, EngineError> {
        let Some(mut names) = self.inner_columns(t) else {
            return Ok(None);
        };
        apply_derived_aliases(t, &mut names)?;
        Ok(Some(names))
    }

    fn inner_columns(&self, t: &TableRef) -> Option<Vec<String>> {
        if let Some(args) = t
            .unnest_expr
            .as_deref()
            .and_then(crate::select::unnest_zip_args)
        {
            return crate::select::unnest_zip::names(
                args,
                self.active_catalog(),
                t.with_ordinality,
            );
        }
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
            // a `q.*` of no item here is of one further out, unknowable here
            let mut found = only.is_none();
            for u in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
                let qual = u.alias.as_deref().unwrap_or(&u.name);
                if only.is_some_and(|o| o != qual) {
                    continue;
                }
                found = true;
                if u.names_a_relation() {
                    let table = self.active_catalog().get_written(&u.name, u.qualified)?;
                    names.extend(table.schema().columns.iter().map(|c| c.name.clone()));
                } else {
                    names.extend(self.derived_columns(u).ok()??);
                }
            }
            if !found {
                return None;
            }
        }
        Some(names)
    }
}

fn apply_derived_aliases(t: &TableRef, names: &mut [String]) -> Result<(), EngineError> {
    let aliases = &t.unnest_column_aliases;
    if aliases.len() > names.len() {
        return Err(EngineError::Raised {
            sqlstate: "42P10".into(),
            message: alloc::format!(
                "table \"{}\" has {} columns available but {} columns specified",
                t.alias.as_deref().unwrap_or_default(),
                names.len(),
                aliases.len()
            ),
        });
    }
    for (n, a) in names.iter_mut().zip(aliases) {
        n.clone_from(a);
    }
    Ok(())
}

/// `outer` are the items of the statements this one is a subquery of.
pub(crate) fn check(
    stmt: &SelectStatement,
    outer: &[(String, Source<'_>)],
) -> Result<(), EngineError> {
    let Some(from) = &stmt.from else {
        return Ok(());
    };
    let mut names: Vec<&str> = outer.iter().map(|(a, _)| a.as_str()).collect();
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
