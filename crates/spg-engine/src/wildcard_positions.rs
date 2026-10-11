//! `ORDER BY <n>` counts the output columns a `*` expands to, as
//! PostgreSQL 18.6 counts them. The position was looked up in the select
//! list as written, where a `*` is one item: `SELECT * FROM t ORDER BY 1`
//! kept the constant 1 as its key, which every row shares, and the rows
//! came back unsorted on every path that did not expand it later.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal, SelectItem, SelectStatement, SrcToken, UnOp};

use crate::{Engine, EngineError};

/// A FROM item's name and its columns, `None` for one it cannot name.
type Source = (String, Vec<Option<String>>);

/// An output column: what can stand in its position's place, if anything
/// can, and its name.
type Out = (Option<Expr>, String);

fn position(o: &spg_sql::ast::OrderBy) -> Option<usize> {
    match o.expr {
        Expr::Literal(Literal::Integer(n)) if n >= 1 && o.collation.is_none() => {
            usize::try_from(n).ok()
        }
        _ => None,
    }
}

impl Engine {
    /// Put each position that a `*` widens in terms of the column or the
    /// item it reaches. Left alone unless every FROM item's columns are
    /// known here.
    pub(crate) fn resolve_wildcard_positions(&self, s: &mut SelectStatement) {
        let Some(outputs) = self.widened_outputs(s) else {
            return;
        };
        for o in &mut s.order_by {
            // an integer item stays a position: a copy would read as one
            if let Some((Some(e), _)) = position(o).and_then(|n| outputs.get(n - 1)) {
                o.expr = e.clone();
            }
        }
    }

    /// A position past the widened select list, refused as PostgreSQL
    /// refuses it.
    pub(crate) fn check_wildcard_positions(&self, s: &SelectStatement) -> Result<(), EngineError> {
        let Some(outputs) = self.widened_outputs(s) else {
            return Ok(());
        };
        match s
            .order_by
            .iter()
            .filter_map(position)
            .find(|n| *n > outputs.len())
        {
            Some(n) => Err(EngineError::Unsupported(alloc::format!(
                "ORDER BY position {n} is not in select list"
            ))),
            None => Ok(()),
        }
    }

    /// The output columns of a select list with a `*` in it, with their
    /// names; `None` when there is no `*`, no position to resolve, or a
    /// FROM item's columns are not known here.
    fn widened_outputs(&self, s: &SelectStatement) -> Option<Vec<Out>> {
        let starred = s
            .items
            .iter()
            .any(|i| !matches!(i, SelectItem::Expr { .. }));
        if !s.unions.is_empty()
            || !s.ctes.is_empty()
            || !starred
            || !s.order_by.iter().any(|o| position(o).is_some())
        {
            return None;
        }
        self.outputs(s)
    }

    fn outputs(&self, s: &SelectStatement) -> Option<Vec<Out>> {
        let (sources, star) = match &s.from {
            Some(from) => self.source_columns(from)?,
            None => (Vec::new(), Vec::new()),
        };
        let mut out = Vec::new();
        for item in &s.items {
            match item {
                SelectItem::Wildcard => out.extend(star.iter().cloned()),
                SelectItem::QualifiedWildcard(w) => {
                    let (q, cols) = sources.iter().find(|(n, _)| n.eq_ignore_ascii_case(w))?;
                    out.extend(cols.iter().map(|c| column(Some(q), c)));
                }
                SelectItem::Expr { expr, alias } => {
                    let int = |e: &Expr| matches!(e, Expr::Literal(Literal::Integer(_)));
                    let negated = matches!(expr, Expr::Unary { op: UnOp::Neg, expr: e } if int(e));
                    let name = alias
                        .clone()
                        .or_else(|| spg_sql::ast::figure_column_name(expr))
                        .unwrap_or_else(|| String::from("?column?"));
                    let fixed = int(expr) || negated;
                    out.push(((!fixed).then(|| expr.clone()), name));
                }
            }
        }
        Some(out)
    }

    /// Each FROM item's name and its columns, for a table or a subquery
    /// whose columns have names of their own, and the columns `*` reads.
    fn source_columns(&self, from: &spg_sql::ast::FromClause) -> Option<(Vec<Source>, Vec<Out>)> {
        let cat = self.active_catalog();
        let mut sources: Vec<Source> = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let (name, columns) = if t.names_a_relation() {
                let table = cat.get_written(&t.name, t.qualified)?;
                let name = t
                    .alias
                    .clone()
                    .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
                (
                    name,
                    table
                        .schema()
                        .columns
                        .iter()
                        .map(|c| Some(c.name.clone()))
                        .collect(),
                )
            } else {
                let body = t.lateral_subquery.as_deref()?;
                let names: Vec<String> = self.outputs(body)?.into_iter().map(|(_, n)| n).collect();
                // a name it lacks or shares cannot read its column back
                let readable = |n: &String| {
                    n != "?column?"
                        && names.iter().filter(|m| m.eq_ignore_ascii_case(n)).count() == 1
                };
                let columns = names
                    .iter()
                    .map(|n| readable(n).then(|| n.clone()))
                    .collect();
                (t.alias.clone()?, columns)
            };
            sources.push((name, columns));
        }
        // a USING or NATURAL join's shared columns come first, once, read
        // by their bare names; then the rest of each side
        let (q, cols) = &sources[0];
        let mut star: Vec<Out> = cols.iter().map(|c| column(Some(q), c)).collect();
        for (j, (q, cols)) in from.joins.iter().zip(&sources[1..]) {
            let shared: Vec<String> = match &j.using_cols {
                Some(u) => u.clone(),
                None if j.natural => cols
                    .iter()
                    .flatten()
                    .filter(|c| star.iter().any(|o| o.1.eq_ignore_ascii_case(c)))
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            let is_shared = |n: &str| shared.iter().any(|c| c.eq_ignore_ascii_case(n));
            let right = cols.iter().filter(|c| !c.as_deref().is_some_and(is_shared));
            let right: Vec<Out> = right.map(|c| column(Some(q), c)).collect();
            star = shared
                .iter()
                .map(|c| column(None, &Some(c.clone())))
                .chain(star.into_iter().filter(|o| !is_shared(&o.1)))
                .chain(right)
                .collect();
        }
        Some((sources, star))
    }
}

fn column(q: Option<&str>, c: &Option<String>) -> Out {
    match c {
        Some(c) => {
            let e = Expr::Column(ColumnName {
                token: SrcToken::NONE,
                qualifier: q.map(String::from),
                name: c.clone(),
            });
            (Some(e), c.clone())
        }
        None => (None, String::from("?column?")),
    }
}
