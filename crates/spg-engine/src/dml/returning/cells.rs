//! The cells and output columns RETURNING adds beside the table's own.

use alloc::string::String;

use alloc::vec::Vec;
use spg_sql::ast::{Expr, SelectItem};
use spg_storage::{ColumnSchema, Value};

use super::Version;
use crate::select::{SYSTEM_COLUMN_TYPES, SYSTEM_COLUMNS};

/// A version's system columns, in `SYSTEM_COLUMNS` order. One block,
/// offsets from 1, as a scan numbers them; there are no per-statement
/// command ids, so cmin and cmax read 0.
pub(crate) fn version_cells(v: Version, xmax: u64, table_oid: i64) -> [Value<'static>; 6] {
    [
        Value::Tid(0, v.pos as u32 + 1),
        Value::Xid(v.xmin as u32),
        Value::Xid(xmax as u32),
        Value::Cid(0),
        Value::Cid(0),
        Value::BigInt(table_oid),
    ]
}

/// The synthetic columns `old.<system column>`, `OLD`, `new.<…>` and
/// `NEW` read, in the order [`image_cells`] fills them.
pub(crate) fn image_columns(syn: &mut Vec<ColumnSchema>) {
    for side in ["old", "new"] {
        for (name, ty) in SYSTEM_COLUMNS.iter().zip(SYSTEM_COLUMN_TYPES) {
            syn.push(ColumnSchema::new(
                alloc::format!("__ret_{side}_{name}"),
                ty,
                true,
            ));
        }
        let row = alloc::format!("__ret_{side}_row");
        syn.push(crate::select::whole_row_projection_schema(
            &row,
            String::new(),
        ));
    }
}

/// Point a bare `old` / `new` at the whole row it names, unless the table
/// has a column of that name, which wins. Whether one was found.
pub(crate) fn rename_whole_rows(expr: &mut Expr, cols: &[ColumnSchema]) -> bool {
    let shadowed = |n: &str| cols.iter().any(|c| c.name.eq_ignore_ascii_case(n));
    let mut found = false;
    let _ = expr.for_each_node_mut::<()>(
        &mut |e| {
            if let Expr::Column(c) = e
                && c.qualifier.is_none()
                && (c.name.eq_ignore_ascii_case("old") || c.name.eq_ignore_ascii_case("new"))
                && !shadowed(&c.name)
            {
                c.name = alloc::format!("__ret_{}_row", c.name.to_ascii_lowercase());
                found = true;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

/// The synthetic column the row itself is read from.
pub(super) const OWN_ROW: &str = "__ret_own_row";

/// Point a bare `t` at the whole row of `t`, unless it has a column of
/// that name. Whether one was found.
pub(super) fn rename_own_row(expr: &mut Expr, cols: &[ColumnSchema], table: &str) -> bool {
    if cols.iter().any(|c| c.name.eq_ignore_ascii_case(table)) {
        return false;
    }
    let mut found = false;
    let _ = expr.for_each_node_mut::<()>(
        &mut |e| {
            if let Expr::Column(c) = e
                && c.qualifier.is_none()
                && c.name.eq_ignore_ascii_case(table)
            {
                c.name = OWN_ROW.into();
                found = true;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

pub(super) fn row_value(
    cols: &[ColumnSchema],
    row: &[Value<'static>],
    order: Option<&[ColumnSchema]>,
) -> Value<'static> {
    let fields = cols.iter().map(|c| c.name.clone()).zip(row.iter().cloned());
    let mut fields: Vec<_> = fields.collect();
    if let Some(order) = order {
        let at = |n: &String| order.iter().position(|c| c.name == *n);
        fields.sort_by_key(|(n, _)| at(n));
    }
    Value::Composite(fields)
}

/// One side's system columns and whole row, or NULLs when it has no row.
pub(crate) fn image_cells(
    v: Option<(Version, u64)>,
    table_oid: i64,
    cols: &[ColumnSchema],
    row: &[Value<'static>],
) -> [Value<'static>; 7] {
    let Some((v, xmax)) = v else {
        return core::array::from_fn(|_| Value::Null);
    };
    let [a, b, c, d, e, f] = version_cells(v, xmax, table_oid);
    [a, b, c, d, e, f, row_value(cols, row, None)]
}

/// A bare system column in the list is named and typed as PG describes
/// it — `ctid` a tid, `xmax` an xid — which `derive_output_columns`
/// cannot do, the name not being in the table's schema.
pub(super) fn name_system_outputs(
    items: &[SelectItem],
    schema_cols: &[ColumnSchema],
    (qualifier, key): (&str, &str),
    system: &[bool; 6],
    columns: &mut [ColumnSchema],
) {
    let mut out_i = 0usize;
    for it in items {
        match it {
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                out_i += schema_cols.len();
            }
            SelectItem::Expr { expr, alias } => {
                let image =
                    |q: &str| q.eq_ignore_ascii_case("old") || q.eq_ignore_ascii_case("new");
                if let Expr::Column(c) = expr
                    && c.qualifier.is_none()
                    && image(&c.name)
                    && !schema_cols
                        .iter()
                        .any(|sc| sc.name.eq_ignore_ascii_case(&c.name))
                    && let Some(col) = columns.get_mut(out_i)
                {
                    let name = alias.clone().unwrap_or_else(|| c.name.to_ascii_lowercase());
                    *col = crate::select::whole_row_projection_schema(&name, key.into());
                } else if let Expr::Column(c) = expr
                    && c.qualifier
                        .as_deref()
                        .is_none_or(|q| q.eq_ignore_ascii_case(qualifier) || image(q))
                    && let Some(k) = SYSTEM_COLUMNS
                        .iter()
                        .position(|s| c.name.eq_ignore_ascii_case(s))
                    && system[k]
                    && let Some(col) = columns.get_mut(out_i)
                {
                    *col = ColumnSchema::new(
                        alias
                            .clone()
                            .unwrap_or_else(|| String::from(SYSTEM_COLUMNS[k])),
                        SYSTEM_COLUMN_TYPES[k],
                        false,
                    );
                }
                out_i += 1;
            }
        }
    }
}

/// An unaliased item PostgreSQL names by what it reads, `tableoid::regclass` as `tableoid`, where
/// the derived name is `?column?`.
pub(super) fn name_as_postgres(
    items: &[SelectItem],
    table_width: usize,
    columns: &mut [ColumnSchema],
) {
    let mut at = 0usize;
    for it in items {
        match it {
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => at += table_width,
            SelectItem::Expr { expr, alias } => {
                if alias.is_none()
                    && let Some(col) = columns.get_mut(at).filter(|c| c.name == "?column?")
                    && let Some(name) = spg_sql::ast::figure_column_name(expr)
                {
                    col.name = name;
                }
                at += 1;
            }
        }
    }
}
