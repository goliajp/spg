//! A function call standing in a FROM list beside other items: `unnest`
//! and `generate_series`, built as the primary position builds them.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{Expr, TableRef};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::eval::{self, EvalContext, EvalError, NO_FUNCTION_HINT};
use crate::{Engine, EngineError};

type Rows = (Vec<Row<'static>>, Vec<ColumnSchema>);

impl Engine {
    /// `unnest(…)` beside other items: one array or several zipped.
    pub(super) fn unnest_item_rows(
        &self,
        tref: &TableRef,
        expr: &Expr,
    ) -> Result<Rows, EngineError> {
        // Multi-arg unnest(a, b, …) — parallel zip via the
        // shared builder; columns alias positionally, default
        // PG's `unnest`; ordinality rides after.
        if let Some(args) = crate::select::unnest_zip_args(expr) {
            let (names, dtypes, rows) =
                crate::select::unnest_zip::rows(args, self.active_catalog())?;
            let n_vals = dtypes.len();
            let mut cols: Vec<ColumnSchema> = dtypes
                .iter()
                .enumerate()
                .map(|(i, dt)| {
                    let name = tref
                        .unnest_column_aliases
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| names[i].clone());
                    ColumnSchema::new(name, *dt, true)
                })
                .collect();
            let rows = with_ordinality(tref, n_vals, &mut cols, rows);
            crate::derived_names::make_unique(&mut cols);
            return Ok((rows, cols));
        }
        let empty_schema: Vec<ColumnSchema> = Vec::new();
        let ctx = EvalContext::new(&empty_schema, None);
        let dummy_row = Row::new(Vec::new());
        // v7.39 (round 236) — a multidimensional array unnests into its
        // elements in row-major order (PG); flatten before the per-variant
        // match, which only knows the 1-D forms.
        let unnest_src = {
            let v = eval::eval_expr(expr, &dummy_row, &ctx).map_err(EngineError::Eval)?;
            crate::eval::values::flatten_2d(&v).unwrap_or(v)
        };
        if let Some(result) =
            crate::select::tsvector_unnest::source(tref, &unnest_src, self.active_catalog())
        {
            return Ok(result);
        }
        let (elem_dtype, rows) = match unnest_src {
            Value::Null => (DataType::Text, Vec::new()),
            Value::TextArray(items) => (
                DataType::Text,
                items
                    .into_iter()
                    .map(|item| {
                        Row::new(alloc::vec![match item {
                            Some(s) => Value::text(s),
                            None => Value::Null,
                        }])
                    })
                    .collect(),
            ),
            Value::IntArray(items) => (
                DataType::Int,
                items
                    .into_iter()
                    .map(|item| {
                        Row::new(alloc::vec![match item {
                            Some(n) => Value::Int(n),
                            None => Value::Null,
                        }])
                    })
                    .collect(),
            ),
            Value::BigIntArray(items) => (
                DataType::BigInt,
                items
                    .into_iter()
                    .map(|item| {
                        Row::new(alloc::vec![match item {
                            Some(n) => Value::BigInt(n),
                            None => Value::Null,
                        }])
                    })
                    .collect(),
            ),
            // every other array value, as in the primary position
            ref v if crate::eval::values::array_len(v).is_some() => {
                crate::select::unnest_zip::one(v)
            }
            other => {
                // the value's type is wrong, not unnest: 42883, as PostgreSQL answers
                return Err(EngineError::Eval(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "function unnest({}) does not exist{NO_FUNCTION_HINT}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }));
            }
        };
        let elem_dtype = crate::describe::srf_types::unnested_srf_type(expr).unwrap_or(elem_dtype);
        let alias = tref.alias.clone().unwrap_or_else(|| "unnest".to_string());
        let col_name = tref.unnest_column_aliases.first().cloned().unwrap_or(alias);
        let mut cols = alloc::vec![ColumnSchema::new(col_name, elem_dtype, true)];
        // a function returning a base type: its alias is that value
        cols[0].scalar_row_source = tref.scalar_fn_item;
        // WITH ORDINALITY — trailing BIGINT counting rows from
        // 1 in element order; second column-alias entry renames.
        let rows = with_ordinality(tref, 1, &mut cols, rows);
        Ok((rows, cols))
    }

    /// `generate_series(…)` beside other items.
    pub(super) fn series_item_rows(
        &self,
        tref: &TableRef,
        args: &[Expr],
    ) -> Result<Rows, EngineError> {
        let (elem_dtype, rows) = crate::select::generate_series_rows(
            args,
            &self.ev_ctx(&[], None),
            &crate::CancelToken::none(),
        )?;
        let alias = tref
            .alias
            .clone()
            .unwrap_or_else(|| alloc::string::String::from("generate_series"));
        let col_name = tref.unnest_column_aliases.first().cloned().unwrap_or(alias);
        let mut cols = alloc::vec![ColumnSchema::new(col_name, elem_dtype, true)];
        let rows = with_ordinality(tref, 1, &mut cols, rows);
        Ok((rows, cols))
    }
}

/// WITH ORDINALITY: a trailing bigint counting the rows from 1, named by
/// the alias list's entry `at` when it has one.
fn with_ordinality(
    tref: &TableRef,
    at: usize,
    cols: &mut Vec<ColumnSchema>,
    rows: Vec<Row<'static>>,
) -> Vec<Row<'static>> {
    if !tref.with_ordinality {
        return rows;
    }
    let name = tref.unnest_column_aliases.get(at).cloned();
    cols.push(ColumnSchema::new(
        name.unwrap_or_else(|| String::from("ordinality")),
        DataType::BigInt,
        false,
    ));
    (rows.into_iter().zip(1_i64..))
        .map(|(row, n)| {
            let mut vals = row.values;
            vals.push(Value::BigInt(n));
            Row::new(vals)
        })
        .collect()
}
