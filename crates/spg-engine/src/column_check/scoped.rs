//! Source and single-column checks shared by ordinary and ordered analysis.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, TableRef};
use spg_storage::Catalog;

use crate::ambiguity::labels;
use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::{Engine, EngineError};

pub(crate) type ColumnSources<'c> = Vec<(String, Source<'c>)>;

pub(crate) mod ordered;

pub(crate) enum Sources<'c> {
    Known(ColumnSources<'c>),
    Unknown,
    Derived,
}

impl Engine {
    pub(crate) fn clause_sources<'c>(
        &self,
        from: &FromClause,
        cat: &'c Catalog,
    ) -> Result<Sources<'c>, EngineError> {
        self.collect_clause_sources(
            core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)),
            cat,
            Self::derived_columns,
        )
    }

    fn collect_clause_sources<'c, 't>(
        &self,
        tables: impl Iterator<Item = &'t TableRef>,
        cat: &'c Catalog,
        describe: fn(&Self, &TableRef) -> Result<Option<Vec<String>>, EngineError>,
    ) -> Result<Sources<'c>, EngineError> {
        let mut sources = Vec::new();
        for t in tables {
            let src = if t.names_a_relation() {
                let Some(table) = cat.get_written(&t.name, t.qualified) else {
                    return Ok(Sources::Unknown);
                };
                Source::Table(table)
            } else {
                match describe(self, t)? {
                    Some(cols) => Source::Derived(cols),
                    None => return Ok(Sources::Derived),
                }
            };
            sources.push((t.alias.clone().unwrap_or_else(|| t.name.clone()), src));
        }
        Ok(Sources::Known(sources))
    }

    pub(crate) fn check_clause_reference(
        &self,
        from: &FromClause,
        items: &[SelectItem],
        sources: &[(String, Source<'_>)],
        outer: &[(String, Source<'_>)],
        c: &ColumnName,
        ctx: &str,
    ) -> Result<(), EngineError> {
        let names_source = |a: &str, c: &spg_sql::ast::ColumnName| {
            self.col_name_eq(a, &c.name)
                || (spg_sql::namespace::is_qualified(a) && spg_sql::namespace::bare_of(a) == c.name)
        };
        let known_here = |c: &spg_sql::ast::ColumnName, ctx: &str| -> bool {
            // a table has the system columns without listing them; a derived
            // table has one only when its select list does
            if crate::select::is_system_column(&c.name) {
                return sources.iter().any(|(a, t)| {
                    c.qualifier.as_ref().is_none_or(|q| labels(a, q))
                        && (t.is_table() || self.source_has(t, &c.name))
                });
            }
            // v7.40.11 — a bare name that IS one of the sources is a
            // WHOLE-ROW reference, not a column: `SELECT to_jsonb(x)
            // FROM emp x` passes the row itself. Sixteen pins said so
            // the first time the select list was checked at all — the
            // other clauses never met the shape because a whole row is
            // something you project, not something you filter on.
            if c.qualifier.is_none() && sources.iter().any(|(a, _)| names_source(a, c)) {
                return true;
            }
            if let Some(q) = &c.qualifier {
                // A qualifier must name one of this statement's sources,
                // and that source must carry the column. An alias
                // REPLACES the written name, which is PostgreSQL's rule
                // and MySQL's: `FROM pg_cast c WHERE pg_cast.oid <> 0`
                // is an error on both.
                return crate::ambiguity::named_by(sources, q)
                    .next()
                    .is_some_and(|(_, t)| self.source_has(t, &c.name));
            }
            sources
                .iter()
                .any(|(_, t)| self.source_has(t, &c.name))
                // An output name the statement itself defines: ORDER BY,
                // GROUP BY and HAVING may all name one.
                //
                // v7.40.11 — but the SELECT LIST cannot name its own
                // output. Letting it made every unknown column in the
                // projection vouch for itself: the reference `nosuchcol`
                // matched the item `nosuchcol` and the check passed. Only
                // the clauses that are evaluated AFTER the projection get
                // this.
                || (ctx != "field list"
                    && items.iter().any(|it| match it {
                    SelectItem::Expr { expr, alias } => {
                        alias.as_deref() == Some(c.name.as_str())
                            || matches!(expr, Expr::Column(pc) if pc.name == c.name)
                    }
                    _ => false,
                }))
        };
        // a qualifier answers from the nearest scope that has it
        let in_outer = |c: &spg_sql::ast::ColumnName| {
            let has = |t: &Source<'_>| {
                self.source_has(t, &c.name)
                    || (crate::select::is_system_column(&c.name) && t.is_table())
            };
            match &c.qualifier {
                Some(q) if sources.iter().any(|(a, _)| labels(a, q)) => false,
                Some(q) => crate::ambiguity::named_by(outer, q)
                    .next()
                    .is_some_and(|(_, t)| has(t)),
                // an outer source's own name is its whole row
                None => outer.iter().any(|(a, t)| has(t) || names_source(a, c)),
            }
        };
        let known = |c: &spg_sql::ast::ColumnName, ctx: &str| known_here(c, ctx) || in_outer(c);
        if !known(c, ctx) {
            if self.sess().speaks_mysql {
                // The QUALIFIER travels with it: MySQL 9.7.2 answers
                // `Unknown column 'j1.nosuch' in 'on clause'`, not the
                // bare name. Measured.
                return Err(mysql_unknown_column(c, ctx));
            }
            // a qualifier naming nothing is the missing TABLE, as on PG
            if let Some(q) = &c.qualifier
                && !sources.iter().chain(outer).any(|(a, _)| labels(a, q))
            {
                return Err(EngineError::Eval(EvalError::UnknownQualifier {
                    token: c.token,
                    qualifier: q.clone(),
                    column: c.name.clone(),
                }));
            }
            // v7.39.2 — and a qualified reference whose qualifier
            // DOES resolve prints the whole thing, unquoted:
            // `column ea.no_such does not exist` (measured on PG
            // 18.6). The bare `column "no_such" does not exist` drops
            // the alias a caller matches on, which is what the
            // sqlx round-20 pin says.
            let e = EngineError::Eval(match &c.qualifier {
                Some(q) => EvalError::QualifiedColumnNotFound {
                    qualifier: q.clone(),
                    column: c.name.clone(),
                    token: c.token,
                },
                None => EvalError::ColumnNotFound {
                    name: c.name.clone(),
                    token: c.token,
                },
            });
            let mut scope = sources.to_vec();
            scope.extend_from_slice(outer);
            return Err(crate::column_hint::hinted(e, &scope, c));
        }
        // a release before 9.2.0 left an ambiguous one to the row that read it
        if !crate::replay_mode::older_release() && self.ambiguous(from, sources, c) {
            let detail = alloc::format!("column reference \"{}\" is ambiguous", c.name);
            return Err(EngineError::At {
                token: c.token,
                inner: alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch {
                    detail,
                })),
            });
        }
        Ok(())
    }
}

fn mysql_unknown_column(column: &ColumnName, clause: &str) -> EngineError {
    let shown = match &column.qualifier {
        Some(q) => alloc::format!("{q}.{}", column.name),
        None => column.name.clone(),
    };
    EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!("Unknown column '{shown}' in '{clause}'"),
    })
}
