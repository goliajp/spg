//! The relations a SELECT's columns can come from, for the collation each
//! column brings: a table's column its declared one, a subquery's or a
//! CTE's column the one its output derived. A relation this cannot see
//! into (a function, a VALUES list) answers nothing.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, FromClause, MergeStatement, TableRef};
use spg_storage::ColumnSchema;

use super::expr::Derived;
use crate::Engine;

/// A query's output columns, by name.
pub(super) type Output = Vec<(String, Derived)>;

enum Cols<'a> {
    Table(&'a [ColumnSchema], &'a spg_storage::Catalog),
    Query(Output),
}

pub(super) struct Scope<'a> {
    rels: Vec<(String, Cols<'a>)>,
    /// The CTEs visible here, which hide a table of the same name.
    ctes: Vec<(String, Output)>,
    parent: Option<&'a Scope<'a>>,
}

impl<'a> Scope<'a> {
    pub(super) const EMPTY: Scope<'static> = Scope {
        rels: Vec::new(),
        ctes: Vec::new(),
        parent: None,
    };

    /// The scope of a SELECT over `from`, whose subqueries' outputs are
    /// `queries` (by the alias each is read through).
    pub(super) fn of(
        engine: &'a Engine,
        ctes: Vec<(String, Output)>,
        from: Option<&FromClause>,
        queries: Vec<(String, Output)>,
        parent: &'a Scope<'a>,
    ) -> Self {
        let mut s = Scope {
            rels: Vec::new(),
            ctes,
            parent: Some(parent),
        };
        let tables = from
            .into_iter()
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
        for t in tables {
            let shown = t
                .alias
                .clone()
                .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&t.name)));
            if let Some(out) = (!t.qualified).then(|| s.cte(&t.name)).flatten() {
                let out = out.clone();
                s.rels.push((shown, Cols::Query(out)));
            } else if let Some(cols) = table_columns(engine, t) {
                s.rels
                    .push((shown, Cols::Table(cols, engine.active_catalog())));
            }
        }
        s.rels
            .extend(queries.into_iter().map(|(a, out)| (a, Cols::Query(out))));
        s
    }

    fn cte(&self, name: &str) -> Option<&Output> {
        let mut scope = Some(self);
        while let Some(s) = scope {
            if let Some((_, out)) = s.ctes.iter().find(|(n, _)| n == name) {
                return Some(out);
            }
            scope = s.parent;
        }
        None
    }

    /// The table `name` alone, for a statement over one table.
    pub(super) fn table(engine: &'a Engine, name: &str, alias: Option<&str>) -> Self {
        let cols = engine
            .table_key(name)
            .and_then(|k| engine.active_catalog().get(&k))
            .map(|t| t.schema().columns.as_slice());
        let shown = String::from(alias.unwrap_or_else(|| spg_sql::namespace::bare_of(name)));
        Scope {
            rels: (cols
                .map(|c| (shown, Cols::Table(c, engine.active_catalog())))
                .into_iter())
            .collect(),
            ctes: Vec::new(),
            parent: None,
        }
    }

    /// A MERGE's target and its source: a CTE, a table, or the query that
    /// answered `source`.
    pub(super) fn merge(
        engine: &'a Engine,
        m: &MergeStatement,
        ctes: Vec<(String, Output)>,
        source: Option<Output>,
    ) -> Self {
        let mut s = Self::table(engine, &m.target, m.target_alias.as_deref());
        let shown = String::from(m.source_name());
        let cte = ctes.iter().find(|(n, _)| *n == m.source).map(|(_, o)| o);
        if let Some(out) = source.or_else(|| cte.cloned()) {
            s.rels.push((shown, Cols::Query(out)));
        } else if let Some(t) = Self::table(engine, &m.source, None).rels.pop() {
            s.rels.push((shown, t.1));
        }
        s.ctes = ctes;
        s
    }

    /// What column `c` brings, if it names one of these relations' columns
    /// (or an enclosing query's).
    pub(super) fn column(&self, c: &ColumnName) -> Derived {
        let mut scope = Some(self);
        while let Some(s) = scope {
            for (shown, cols) in &s.rels {
                if c.qualifier.as_deref().is_some_and(|q| q != shown) {
                    continue;
                }
                match cols {
                    Cols::Table(cols, cat) => {
                        if let Some(col) = cols.iter().find(|col| col.name == c.name) {
                            return crate::collate_identity::of_column(col, Some(cat))
                                .map_or(Derived::Default, |n| Derived::Implicit(n, c.token));
                        }
                    }
                    Cols::Query(out) => {
                        if let Some((_, d)) = out.iter().find(|(n, _)| *n == c.name) {
                            return d.read_at(c.token);
                        }
                    }
                }
            }
            scope = s.parent;
        }
        Derived::None
    }
}

fn table_columns<'a>(engine: &'a Engine, t: &TableRef) -> Option<&'a [ColumnSchema]> {
    if t.lateral_subquery.is_some()
        || t.table_fn_call.is_some()
        || t.unnest_expr.is_some()
        || t.generate_series_args.is_some()
        || t.rows_from.is_some()
        || t.json_table.is_some()
        || t.xml_table.is_some()
    {
        return None;
    }
    let key = engine.table_key(&t.name)?;
    Some(
        engine
            .active_catalog()
            .get(&key)?
            .schema()
            .columns
            .as_slice(),
    )
}
