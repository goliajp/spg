//! What an `UPDATE … FROM` or a `DELETE … USING` reads of its sources
//! outside the WHERE: a source column is the correlated subquery the
//! parser builds for a qualified one, over the same FROM and WHERE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, SrcToken};
use spg_storage::ColumnSchema;

use crate::subquery::scope_names::Scope;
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
            let cols = self.one_source_columns(t);
            let name = (t.alias.clone())
                .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
            sources.push((name, cols));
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
                    }
                    SelectItem::QualifiedWildcard(w)
                        if let Some((q, cols)) = sources.iter().find(|(q, _)| *q == w) =>
                    {
                        out.extend(cols.iter().map(|c| read(&qualified(q, c), c)));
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
        let items = returning.iter_mut().flatten().filter_map(|i| match i {
            SelectItem::Expr { expr, alias } => {
                if let (Expr::Column(c), None) = (&*expr, &*alias) {
                    *alias = Some(c.name.clone());
                }
                Some(expr)
            }
            _ => None,
        });
        let names = Names {
            target: target_cols,
            sources: &sources,
            src,
            cat: self.active_catalog(),
        };
        // the condition reads both, each by its own names; a release before
        // 9.2.0 read a name both have as a source's there, and as the
        // target's elsewhere, but for one a SET value reads plainly
        let older = crate::replay_mode::older_release();
        let mut both = Ok(());
        if let Some(w) = src.sub_where.as_ref().filter(|_| !older) {
            crate::expr_analysis::visit_expr_columns_and_subqueries(
                w,
                &mut |c| {
                    if both.is_ok() && c.qualifier.is_none() {
                        both = names.reads_source(c, &[]).map(|_| ());
                    }
                },
                &mut |_| {},
            );
        }
        both?;
        let mut plain = Vec::new();
        for expr in exprs {
            if older {
                plainly_read(expr, &mut plain);
            }
            names.resolve(expr, &[])?;
        }
        for c in plain.iter().filter(|c| c.qualifier.is_none()) {
            names.refuse_in_both(c)?;
        }
        for expr in items {
            names.resolve(expr, &[])?;
        }
        Ok(true)
    }
}

/// The names a release before 9.2.0 looked up in a SET value.
fn plainly_read(e: &Expr, out: &mut Vec<ColumnName>) {
    match e {
        Expr::Column(c) => out.push(c.clone()),
        Expr::Binary { lhs, rhs, .. } => {
            plainly_read(lhs, out);
            plainly_read(rhs, out);
        }
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } => plainly_read(expr, out),
        Expr::FunctionCall { args, .. } => args.iter().for_each(|a| plainly_read(a, out)),
        _ => {}
    }
}

impl Engine {
    /// The columns of one source, a function's those its call describes.
    pub(super) fn one_source_columns(&self, t: &spg_sql::ast::TableRef) -> Vec<String> {
        if let (_, Some(cols)) = self.table_qual_and_columns(t) {
            return cols;
        }
        let all = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(FromClause {
                primary: t.clone(),
                joins: Vec::new(),
            }),
            ..SelectStatement::default()
        };
        let cols = crate::describe::describe_select_columns(
            &all,
            self.active_catalog(),
            crate::describe::Typing::Static,
            &[],
            0,
        );
        let named = t.unnest_column_aliases.iter().cloned();
        let rest = cols.into_iter().skip(t.unnest_column_aliases.len());
        named.chain(rest.map(|c| c.name)).collect()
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
        limit: Some(spg_sql::ast::LimitExpr::Literal(1)),
        ..spg_sql::ast::SelectStatement::default()
    }))
}

/// The columns the target and the sources have.
struct Names<'a> {
    target: &'a [ColumnSchema],
    sources: &'a [(String, Vec<String>)],
    src: &'a spg_sql::ast::UpdateFromSources,
    cat: &'a spg_storage::Catalog,
}

impl Names<'_> {
    /// Does `c` read a source, where no scope of `inner` has the name?
    fn reads_source(&self, c: &ColumnName, inner: &[Scope]) -> Result<bool, EngineError> {
        let named = |q: &str| self.sources.iter().any(|(s, _)| s.eq_ignore_ascii_case(q));
        if let Some(q) = &c.qualifier {
            return Ok(named(q) && !inner.iter().any(|s| s.hides(q)));
        }
        let own = |s: &Scope| {
            let names = s.names.as_ref();
            names.is_none_or(|n| n.contains(&c.name)) || s.hides(&c.name)
        };
        if inner.iter().any(own) {
            return Ok(false);
        }
        if !crate::replay_mode::older_release() {
            self.refuse_in_both(c)?;
        }
        let (in_target, in_source) = self.held_by(c);
        // a source's own name is its whole row
        Ok(!in_target && (in_source || named(&c.name)))
    }

    /// Whether the target, and whether a source, has a column named as `c`.
    fn held_by(&self, c: &ColumnName) -> (bool, bool) {
        let in_target = (self.target.iter()).any(|t| t.name.eq_ignore_ascii_case(&c.name));
        let mut all = self.sources.iter().flat_map(|(_, cols)| cols);
        (in_target, all.any(|s| s.eq_ignore_ascii_case(&c.name)))
    }

    fn refuse_in_both(&self, c: &ColumnName) -> Result<(), EngineError> {
        if self.held_by(c) == (true, true) {
            let msg = alloc::format!("column reference \"{}\" is ambiguous", c.name);
            return Err(EngineError::At {
                token: c.token,
                inner: alloc::boxed::Box::new(EngineError::Unsupported(msg)),
            });
        }
        Ok(())
    }

    /// Rewrite each leaf of `e` that names a source's column into the
    /// correlated subquery the parser builds for a qualified one.
    fn resolve(&self, e: &mut Expr, inner: &[Scope]) -> Result<(), EngineError> {
        e.for_each_node_mut::<EngineError>(
            &mut |n| {
                if let Expr::Column(c) = n
                    && self.reads_source(c, inner)?
                {
                    *n = source_subquery(n.clone(), self.src);
                }
                Ok(())
            },
            &mut |s| {
                // the parser's own, and this walk's
                if s.from.as_ref() == Some(&self.src.from) && s.where_ == self.src.sub_where {
                    return Ok(());
                }
                let mut within = inner.to_vec();
                within.push(Scope::of(s, self.cat));
                crate::substitute::walk_select_exprs_mut(s, &mut |x| self.resolve(x, &within))
            },
        )
    }
}
