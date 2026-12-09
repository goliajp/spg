//! The column names a FROM item gives a USING / NATURAL join.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement, TableRef};

use crate::Engine;

impl Engine {
    /// The qualifier a column reference would use for this table (alias if
    /// present, else the table name) plus its ordered column-name list
    /// (`None` for a non-catalog source).
    pub(crate) fn table_qual_and_columns(&self, tref: &TableRef) -> (String, Option<Vec<String>>) {
        let qual = tref.alias.clone().unwrap_or_else(|| tref.name.clone());
        // v7.39 (round 778, F31-F1) — a derived table / VALUES source
        // has a resolvable schema too: the `x(id, v)` alias list wins,
        // else the inner projection's own output names (PG accepts
        // USING/NATURAL over these; SPG refused with "requires table
        // sources with known schemas").
        if let Some(inner) = tref.lateral_subquery.as_deref() {
            let aliases = &tref.unnest_column_aliases;
            // the list renames the leading columns; the rest keep their names
            let renamed = self.projected_names(inner).map(|mut names| {
                for (n, a) in names.iter_mut().zip(aliases) {
                    n.clone_from(a);
                }
                names
            });
            let listed = (!aliases.is_empty()).then(|| aliases.clone());
            return (qual, renamed.or(listed));
        }
        // a JSON_TABLE's columns are the ones its COLUMNS clause writes
        if let Some(jt) = tref.json_table.as_deref() {
            let cols = crate::select::json_table_schema_pub(&jt.columns);
            return (qual, Some(cols.into_iter().map(|c| c.name).collect()));
        }
        // a ROWS FROM list's columns, as its alias list renames them
        if tref.rows_from.is_some() {
            let cols = crate::select::rows_from::columns(tref, self.active_catalog());
            let names = cols.map(|mut cols| {
                crate::derived_names::rename(&mut cols, tref);
                cols.into_iter().map(|c| c.name).collect()
            });
            return (qual, names);
        }
        if !tref.names_a_relation() {
            return (qual, None);
        }
        let cols = self
            .active_catalog()
            .get_written(&tref.name, tref.qualified)
            .map(|t| {
                let mysql = self.sess().speaks_mysql;
                let cols = t.schema().columns.iter();
                let cols = cols.filter(|c| !mysql || crate::mysql_invisible::visible(c));
                cols.map(|c| c.name.clone()).collect()
            });
        (qual, cols)
    }

    /// The output column names of `sel`, a `*` expanded over its FROM.
    /// `None` when a name is not knowable here.
    fn projected_names(&self, sel: &SelectStatement) -> Option<Vec<String>> {
        let mut names: Vec<String> = Vec::with_capacity(sel.items.len());
        for item in &sel.items {
            match item {
                SelectItem::Expr { expr, alias } => names.push(
                    alias
                        .clone()
                        .unwrap_or_else(|| crate::select::default_output_name(expr, false)),
                ),
                SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                    let from = sel.from.as_ref()?;
                    // A merge inside changes which columns `*` gives.
                    if from
                        .joins
                        .iter()
                        .any(|j| j.natural || j.using_cols.is_some())
                    {
                        return None;
                    }
                    let only = match item {
                        SelectItem::QualifiedWildcard(q) => Some(q),
                        _ => None,
                    };
                    let refs =
                        core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
                    for t in refs {
                        let (q, cols) = self.table_qual_and_columns(t);
                        if only.is_none_or(|o| o.eq_ignore_ascii_case(&q)) {
                            names.extend(cols?);
                        }
                    }
                }
            }
        }
        Some(names)
    }
}
