//! The columns a LATERAL subquery gives, learnt before any row: by running
//! it read-only, or, where it reads an outer column, from its shape.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType};

use super::synth_lateral_col_name;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// A LATERAL subquery's columns, `outer` being the columns it can read.
    pub(super) fn lateral_probe_schema(
        &self,
        inner: &SelectStatement,
        outer: &[ColumnSchema],
    ) -> Result<Vec<ColumnSchema>, EngineError> {
        match self.execute_readonly_select_for_lateral_probe(inner) {
            Ok(QueryResult::Rows { columns, .. }) => Ok(columns),
            // an outer reference stopped the probe: the shape comes from
            // the FROM item or the items, the outer columns typing them
            _ => {
                // a wrapped correlated ROWS FROM list, typed by the outer columns
                if let [SelectItem::Wildcard] = inner.items.as_slice()
                    && let Some(from) = &inner.from
                    && from.joins.is_empty()
                    && let Some(cols) = crate::select::rows_from::columns_in(
                        &from.primary,
                        self.active_catalog(),
                        outer,
                    )
                {
                    return Ok(cols);
                }
                // `SELECT * FROM <srf>(… outer.col …)`, the wrapped correlated
                // SRF: its alias list names the columns, else the alias or
                // the function, and WITH ORDINALITY adds the counter
                if let [SelectItem::Wildcard] = inner.items.as_slice()
                    && let Some(from) = &inner.from
                    && from.joins.is_empty()
                    && (from.primary.unnest_expr.is_some()
                        || from.primary.generate_series_args.is_some())
                {
                    let t = &from.primary;
                    if let Some(args) = t
                        .unnest_expr
                        .as_deref()
                        .and_then(crate::select::unnest_zip_args)
                    {
                        return Ok(crate::select::unnest_zip::schema(
                            t,
                            args,
                            outer,
                            self.active_catalog(),
                        ));
                    }
                    let cat = Some(self.active_catalog());
                    // an unnested array's element type, read against the outer columns
                    let elem_dtype = match (&t.generate_series_args, t.unnest_expr.as_deref()) {
                        (Some(a), _) => crate::describe::series::series_type(a, outer, cat),
                        (None, Some(a)) => crate::describe::srf_types::unnested_srf_type(a)
                            .or_else(|| {
                                crate::describe::describe_expr_type(a, outer)
                                    .and_then(crate::describe::array_element_type)
                            })
                            .unwrap_or(DataType::Text),
                        (None, None) => DataType::Text,
                    };
                    let first = t
                        .unnest_column_aliases
                        .first()
                        .cloned()
                        .or_else(|| t.alias.clone())
                        .unwrap_or_else(|| t.name.clone());
                    let mut out = alloc::vec![ColumnSchema::new(first, elem_dtype, true)];
                    if t.with_ordinality {
                        let ord = t
                            .unnest_column_aliases
                            .get(1)
                            .cloned()
                            .unwrap_or_else(|| "ordinality".to_string());
                        out.push(ColumnSchema::new(ord, DataType::BigInt, false));
                    }
                    return Ok(out);
                }
                // a wrapped JSON_TABLE or XMLTABLE declares its columns, and
                // a function its RETURNS TABLE or one column named after the
                // call's alias
                if let Some(from) = &inner.from
                    && from.joins.is_empty()
                    && matches!(inner.items.as_slice(), [SelectItem::Wildcard])
                    && (from.primary.json_table.is_some() || from.primary.xml_table.is_some())
                {
                    let cat = Some(self.active_catalog());
                    return match from.primary.json_table.as_deref() {
                        Some(jt) => Ok(crate::select::json_table_schema_pub(&jt.columns)),
                        None => crate::select::xml_table::schema(&from.primary, cat),
                    };
                }
                // `jsonb_each(…)` alone, held apart from the other calls
                if let Some(from) = &inner.from
                    && from.joins.is_empty()
                    && matches!(inner.items.as_slice(), [SelectItem::Wildcard])
                    && let Some((fn_name, _)) = &from.primary.jsonb_each_text_arg
                    && let Some(cols) = crate::table_fn_shape::columns(fn_name)
                {
                    return Ok(cols);
                }
                if let Some(from) = &inner.from
                    && from.joins.is_empty()
                    && matches!(inner.items.as_slice(), [SelectItem::Wildcard])
                    && let Some((fn_name, args)) = from.primary.table_fn_call.as_deref()
                {
                    // the built-in table functions with a fixed shape
                    if let Some(cols) = crate::table_fn_shape::call_columns(
                        &fn_name.to_ascii_lowercase(),
                        args,
                        outer,
                    ) {
                        return Ok(cols);
                    }
                    let cat = self.active_catalog();
                    if let Some(def) = crate::table_fn_shape::called(cat, fn_name, args, outer) {
                        let declared = def.returns.trim();
                        let upper = declared.to_ascii_uppercase();
                        if let Some(cols) = crate::select::returns_table_columns(declared) {
                            return Ok(cols);
                        }
                    }
                    // a scalar function, built-in or the user's, is one column
                    // named after the call's alias, else the function
                    let cname = from
                        .primary
                        .alias
                        .clone()
                        .unwrap_or_else(|| spg_sql::namespace::bare_of(fn_name).into());
                    return Ok(alloc::vec![ColumnSchema::new(cname, DataType::Text, true)]);
                }
                let cat = self.active_catalog();
                let described = crate::describe::describe_select_columns_over(
                    inner,
                    cat,
                    crate::describe_sample::Typing::Static,
                    &[],
                    0,
                    outer,
                );
                if !described.is_empty() {
                    return Ok(described);
                }
                // a FROM item the description could not resolve
                let mut scope = outer.to_vec();
                if let Some(from) = &inner.from {
                    let rel = crate::describe::relation_columns(
                        &from.primary,
                        cat,
                        crate::describe_sample::Typing::Static,
                        &[],
                        0,
                    );
                    scope.extend(rel.unwrap_or_default());
                }
                let mut out: Vec<ColumnSchema> = Vec::new();
                for (i, item) in inner.items.iter().enumerate() {
                    let (name, ty) = match item {
                        SelectItem::Expr { alias, expr } => (
                            alias
                                .clone()
                                .unwrap_or_else(|| synth_lateral_col_name(expr, i)),
                            crate::describe::describe_expr_in(expr, &scope, Some(cat))
                                .map_or(DataType::Text, |s| s.ty),
                        ),
                        // `*` over a FROM subquery is its columns, a wrapped SRF's among them
                        SelectItem::Wildcard
                            if let Some(q) = inner.from.as_ref().and_then(|f| {
                                f.joins
                                    .is_empty()
                                    .then_some(f.primary.lateral_subquery.as_deref())?
                            }) =>
                        {
                            out.extend(self.lateral_probe_schema(q, outer)?);
                            continue;
                        }
                        SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                            (alloc::format!("col{i}"), DataType::Text)
                        }
                    };
                    out.push(ColumnSchema::new(name, ty, true));
                }
                Ok(out)
            }
        }
    }
}
