use alloc::string::String;

use crate::{Engine, EngineError};

use super::view_columns;

impl Engine {
    /// Every `*` in a view body replaced with the columns it stands for,
    /// as PostgreSQL stores them, when the FROM columns can be named unambiguously.
    ///
    /// # Errors
    /// The qualifier of `q.*` naming no relation in the FROM.
    pub(super) fn expand_view_wildcards(
        &self,
        body: &mut spg_sql::ast::SelectStatement,
    ) -> Result<(), EngineError> {
        self.expand_wildcards(body, false, &[])
    }

    /// The same, `derived` expanding the `*` of derived tables too: a MySQL
    /// CREATE TABLE … SELECT reads each column back to what computes it.
    /// `around` are the WITH queries `body` may read beside its own; a `*`
    /// over one is left as written.
    ///
    /// # Errors
    /// As [`Self::expand_view_wildcards`].
    pub(super) fn expand_wildcards(
        &self,
        body: &mut spg_sql::ast::SelectStatement,
        derived: bool,
        around: &[&spg_sql::ast::Cte],
    ) -> Result<(), EngineError> {
        use spg_sql::ast::SelectItem;
        let own = body.ctes.clone();
        let mut with: alloc::vec::Vec<_> = own.iter().collect();
        with.extend(around);
        // a FROM subquery's `*` too, as PostgreSQL stores every one expanded
        for t in (body.from.iter_mut()).flat_map(|f| {
            core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
        }) {
            if let Some(q) =
                (t.lateral_subquery.as_deref_mut()).filter(|_| !t.srf_wrapper && !t.nested_join)
            {
                self.expand_wildcards(q, derived, &with)?;
            }
        }
        if crate::mysql_derived::with_queries::reads_one(body, &with) {
            return Ok(());
        }
        if view_columns::nested_join_stars(self.active_catalog(), body, &with) {
            return Ok(());
        }
        let Some(from) = &body.from else {
            return Ok(());
        };
        if !body.ctes.is_empty() || !body.unions.is_empty() {
            return Ok(());
        }
        // Each relation as it is named in the FROM, with the columns the
        // catalog gives it. A relation this cannot resolve leaves every `*` alone.
        let mut rels: alloc::vec::Vec<(String, alloc::vec::Vec<String>)> = alloc::vec::Vec::new();
        for r in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let label = r.alias.clone().unwrap_or_else(|| r.name.clone());
            let mixed_rows = r.rows_from.as_ref().is_some_and(|items| items.len() > 1);
            // a ROWS FROM list beside another item is named by its own columns too
            let rows = mixed_rows || (r.rows_from.is_some() && !from.joins.is_empty());
            if (from.joins.is_empty() && r.written_values) || rows {
                let Some(cols) = crate::describe::relation_columns(
                    r,
                    self.active_catalog(),
                    crate::describe::Typing::Static,
                    &with,
                    0,
                ) else {
                    return Ok(());
                };
                let names: alloc::vec::Vec<_> = cols.into_iter().map(|col| col.name).collect();
                if names.iter().enumerate().any(|(i, name)| {
                    names[..i].iter().any(|prior| {
                        if mixed_rows {
                            prior.eq_ignore_ascii_case(name)
                        } else {
                            prior == name
                        }
                    })
                }) {
                    return Ok(());
                }
                rels.push((label, names));
                continue;
            }
            if let Some(x) = r.wrapped_xml_table() {
                let cols = crate::select::xml_table::schema(x, Some(self.active_catalog()))?;
                rels.push((label, cols.into_iter().map(|c| c.name).collect()));
                continue;
            }
            let fn_item = || crate::table_fn_shape::function_item(r);
            let cat = self.active_catalog();
            if let Some(cols) = (self.renamed_relation_columns(r))
                .or_else(|| {
                    fn_item().and_then(|(f, _)| crate::table_fn_shape::item_columns_in(cat, f))
                })
                .or_else(|| view_columns::json_table_columns(r))
                .or_else(|| view_columns::derived_table_columns(cat, derived.then_some(r)?, &with))
            {
                rels.push((label, cols));
                continue;
            }
            if !r.names_a_relation() {
                return Ok(());
            }
            let Some(columns) = self.relation_column_names(&r.name, r.qualified) else {
                return Ok(());
            };
            rels.push((label, columns));
        }
        if rels.is_empty()
            || !body
                .items
                .iter()
                .any(|i| matches!(i, SelectItem::Wildcard | SelectItem::QualifiedWildcard(_)))
        {
            return Ok(());
        }
        // One relation: PG writes the columns bare, alias or not; more than one, qualified.
        let qualify = rels.len() > 1;
        let star = view_columns::star_columns(&rels, &from.joins);
        let mut out: alloc::vec::Vec<SelectItem> = alloc::vec::Vec::new();
        for item in core::mem::take(&mut body.items) {
            match item {
                SelectItem::Wildcard => {
                    for (q, c) in &star {
                        out.push(view_columns::wildcard_column_item(
                            q.clone().filter(|_| qualify),
                            c.clone(),
                        ));
                    }
                }
                SelectItem::QualifiedWildcard(qualifier) => {
                    let Some((label, cols)) = rels
                        .iter()
                        .find(|(l, _)| l.eq_ignore_ascii_case(&qualifier))
                    else {
                        // A qualifier naming no relation: leave it, and
                        // the body's own resolution raises PG's error.
                        out.push(SelectItem::QualifiedWildcard(qualifier));
                        continue;
                    };
                    for c in cols {
                        out.push(view_columns::wildcard_column_item(
                            qualify.then(|| label.clone()),
                            c.clone(),
                        ));
                    }
                }
                other => out.push(other),
            }
        }
        body.items = out;
        Ok(())
    }
}
