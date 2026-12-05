//! A FROM item's whole row, `row_to_json(t)` or `(t).a`.

use super::*;

pub(super) fn whole_row_owner<'a>(ctx: &'a EvalContext<'_>, name: &str) -> Option<&'a str> {
    crate::implicit_alias::whole_row_item(ctx.table_alias, ctx.columns, name)
}

/// v7.38 (read01, T9) — build the whole-row `Value::Composite` for `alias`
/// from the current row. In a single-table / subquery scan the schema column
/// names are already bare, so every column becomes a field. In a joined
/// schema the columns are `alias.col` composites; keep only this alias's and
/// strip the prefix so the composite field names match PG's (the base column
/// names).
pub(super) fn whole_row_composite(
    row: &Row<'_>,
    ctx: &EvalContext<'_>,
    alias: &str,
) -> Result<Value<'static>, EvalError> {
    let prefix = alloc::format!("{alias}.");
    let joined: Vec<(usize, &str)> = ctx
        .columns
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.name.strip_prefix(&prefix).map(|bare| (i, bare)))
        .collect();
    // a function returning a base type has that scalar as its row type:
    // `SELECT j FROM jsonb_array_elements('[1,2]') j` is `1`, not `(1)`; a
    // one-column table or subquery does not collapse, hence the marker
    if let Some(i) = crate::describe::srf_types::lone_scalar_row(ctx.columns) {
        return rehydrate_cell(i, row, ctx);
    }
    if let Some((first, _)) = joined.first()
        && ctx
            .padded
            .borrow()
            .iter()
            .any(|(from, to)| (*from..*to).contains(first))
    {
        return Ok(Value::Null);
    }
    if let [(i, _)] = joined.as_slice()
        && ctx.columns[*i].scalar_row_source
    {
        return rehydrate_cell(*i, row, ctx);
    }
    // a catalog relation's system columns are not of its row, as `*` skips them
    let carries_system = ctx.columns.iter().any(|s| s.name.ends_with("ctid"));
    let system = carries_system.then(|| crate::select::synthetic_system_positions(ctx.columns));
    let kept = |i: &usize| system.as_ref().is_none_or(|skip| !skip[*i]);
    // each field is rehydrated, so a composite column inside reads as
    // `(1,one)`, not as the JSON it is stored as
    let fields: Vec<(String, Value<'static>)> = if joined.is_empty() {
        (0..ctx.own_columns.unwrap_or(ctx.columns.len()))
            .filter(kept)
            .map(|i| Ok((row_name(&ctx.columns[i]).to_string(), field(i, row, ctx)?)))
            .collect::<Result<_, EvalError>>()?
    } else {
        joined
            .into_iter()
            .filter(|(i, _)| kept(i))
            .map(|(i, bare)| {
                let name = ctx.columns[i].row_name.as_deref().unwrap_or(bare);
                Ok((name.to_string(), field(i, row, ctx)?))
            })
            .collect::<Result<_, EvalError>>()?
    };
    Ok(Value::Composite(fields))
}

/// Column `i` as a field of the row, carrying its type where the value cannot.
fn field(i: usize, row: &Row<'_>, ctx: &EvalContext<'_>) -> Result<Value<'static>, EvalError> {
    let v = rehydrate_cell(i, row, ctx)?;
    Ok(crate::eval::record_tz::tag(v, ctx.columns[i].ty))
}

/// A column's name as a whole-row reference names its field.
fn row_name(c: &spg_storage::ColumnSchema) -> &str {
    c.row_name.as_deref().unwrap_or(&c.name)
}

/// The field `(t).field` reads when a column list renamed `t`'s columns
/// (`FROM r AS t(p)`): it is named as the columns are, though the row type
/// keeps the table's names. `None` when nothing is renamed.
pub(crate) fn renamed_field<'a>(
    base: &Expr,
    field: &str,
    ctx: &'a EvalContext<'_>,
) -> Option<Result<&'a str, EvalError>> {
    let Expr::Column(c) = base else {
        return None;
    };
    if c.qualifier.is_some() || !matches!(locate_column(c, ctx), Ok(None)) {
        return None;
    }
    let prefix = alloc::format!("{}.", whole_row_owner(ctx, &c.name)?);
    let joined = |s: &'a spg_storage::ColumnSchema| s.name.strip_prefix(&prefix).map(|b| (b, s));
    let mut mine: Vec<(&str, &spg_storage::ColumnSchema)> =
        ctx.columns.iter().filter_map(joined).collect();
    if mine.is_empty() {
        mine = ctx.columns.iter().map(|s| (s.name.as_str(), s)).collect();
    }
    if mine.iter().all(|(_, s)| s.row_name.is_none()) {
        return None;
    }
    let found = mine.into_iter().find(|(n, _)| *n == field);
    Some(
        found
            .map(|(n, s)| s.row_name.as_deref().unwrap_or(n))
            .ok_or_else(|| {
                // a whole-row reference to a table, worded as PostgreSQL words it
                EvalError::TypeMismatch {
                    detail: alloc::format!("column {}.{field} does not exist", c.name),
                }
            }),
    )
}
