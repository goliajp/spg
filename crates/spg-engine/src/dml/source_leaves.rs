//! What an `UPDATE … FROM` or a `DELETE … USING` reads of its sources
//! outside the WHERE: a source column is the correlated subquery the
//! parser builds for a qualified one, over the same FROM and WHERE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SrcToken};
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

impl Engine {
    /// Rewrites `exprs` and RETURNING's leaves that only a source has;
    /// a RETURNING column keeps its name. RETURNING's `*` is the target's
    /// columns and then each source's, and `s.*` a source's own, as on
    /// PostgreSQL 18.6; `s.*` was read as the target's.
    pub(super) fn resolve_source_leaves<'e>(
        &self,
        src: &spg_sql::ast::UpdateFromSources,
        target_cols: &[ColumnSchema],
        exprs: impl Iterator<Item = &'e mut Expr>,
        returning: &'e mut Option<Vec<SelectItem>>,
    ) -> Result<bool, EngineError> {
        // The sources' columns, by the names they are known by.
        let mut sources: Vec<(String, Vec<String>)> = Vec::new();
        for t in core::iter::once(&src.from.primary).chain(src.from.joins.iter().map(|j| &j.table))
        {
            if let (_, Some(cols)) = self.table_qual_and_columns(t) {
                let name = (t.alias.clone())
                    .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
                sources.push((name, cols));
            }
        }
        if sources.is_empty() {
            return Ok(false);
        }
        // what `*` reads of the sources: a USING join's as its rewrite has it
        let star: Vec<(Expr, String)> = if crate::join_using::merges(&src.from) {
            let probe = spg_sql::ast::SelectStatement {
                items: alloc::vec![SelectItem::Wildcard],
                from: Some(src.from.clone()),
                ..spg_sql::ast::SelectStatement::default()
            };
            let items = self.desugar_using_natural(&probe)?.map(|p| p.items);
            let named = items.into_iter().flatten().filter_map(|i| match i {
                SelectItem::Expr { expr, alias } => Some((expr, alias?)),
                _ => None,
            });
            named.collect()
        } else {
            let each = sources
                .iter()
                .map(|(q, cols)| cols.iter().map(|c| (qualified(q, c), c.clone())));
            each.flatten().collect()
        };
        let mut changed = false;
        if let Some(items) = returning.as_mut() {
            let read = |e: &Expr, c: &String| SelectItem::Expr {
                expr: source_subquery(e.clone(), src),
                alias: Some(c.clone()),
            };
            let mut out = Vec::with_capacity(items.len());
            for it in items.drain(..) {
                match it {
                    SelectItem::Wildcard => {
                        out.push(SelectItem::Wildcard);
                        out.extend(star.iter().map(|(e, c)| read(e, c)));
                        changed = true;
                    }
                    SelectItem::QualifiedWildcard(w)
                        if let Some((q, cols)) = sources.iter().find(|(q, _)| *q == w) =>
                    {
                        out.extend(cols.iter().map(|c| read(&qualified(q, c), c)));
                        changed = true;
                    }
                    // a source column the parser read through its subquery
                    // is named as a select list names it
                    SelectItem::Expr { expr, alias: None }
                        if matches!(expr, Expr::ScalarSubquery(_)) =>
                    {
                        let alias = Some(crate::select::default_output_name(&expr, false));
                        out.push(SelectItem::Expr { expr, alias });
                    }
                    other => out.push(other),
                }
            }
            *items = out;
        }
        let in_target = |n: &str| target_cols.iter().any(|c| c.name.eq_ignore_ascii_case(n));
        let in_source = |n: &str| {
            let mut all = sources.iter().flat_map(|(_, cols)| cols);
            all.any(|c| c.eq_ignore_ascii_case(n))
        };
        let items = returning.iter_mut().flatten().filter_map(|i| match i {
            SelectItem::Expr { expr, alias } => {
                if let (Expr::Column(c), None) = (&*expr, &*alias) {
                    *alias = Some(c.name.clone());
                }
                Some(expr)
            }
            _ => None,
        });
        for expr in exprs.chain(items) {
            resolve_unqualified_source_leaf(expr, &in_target, &in_source, src, &mut changed)?;
        }
        Ok(changed)
    }
}

fn qualified(q: &str, c: &str) -> Expr {
    Expr::Column(ColumnName {
        token: SrcToken::NONE,
        qualifier: Some(String::from(q)),
        name: String::from(c),
    })
}

/// `e` read from the source row its target row joins.
fn source_subquery(e: Expr, src: &spg_sql::ast::UpdateFromSources) -> Expr {
    Expr::ScalarSubquery(alloc::boxed::Box::new(spg_sql::ast::SelectStatement {
        items: alloc::vec![SelectItem::Expr {
            expr: e,
            alias: None
        }],
        from: Some(src.from.clone()),
        where_: src.sub_where.clone(),
        ..spg_sql::ast::SelectStatement::default()
    }))
}

/// v7.39 (round 533) — rewrite an unqualified leaf that names a source
/// column into the correlated subquery the parser builds for a
/// qualified one.
fn resolve_unqualified_source_leaf(
    e: &mut Expr,
    in_target: &dyn Fn(&str) -> bool,
    in_source: &dyn Fn(&str) -> bool,
    src: &spg_sql::ast::UpdateFromSources,
    changed: &mut bool,
) -> Result<(), EngineError> {
    match e {
        Expr::Column(c) if c.qualifier.is_none() => {
            if in_target(&c.name) && in_source(&c.name) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "column reference \"{}\" is ambiguous",
                    c.name
                )));
            }
            if in_source(&c.name) {
                *e = source_subquery(e.clone(), src);
                *changed = true;
            }
            Ok(())
        }
        Expr::Binary { lhs, rhs, .. } => {
            resolve_unqualified_source_leaf(lhs, in_target, in_source, src, changed)?;
            resolve_unqualified_source_leaf(rhs, in_target, in_source, src, changed)
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } => {
            resolve_unqualified_source_leaf(expr, in_target, in_source, src, changed)
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                resolve_unqualified_source_leaf(a, in_target, in_source, src, changed)?;
            }
            Ok(())
        }
        // Anything else keeps the scope it had; a subquery brings its
        // own FROM and is not this walk's business.
        _ => Ok(()),
    }
}
