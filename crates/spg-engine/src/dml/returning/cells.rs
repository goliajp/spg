//! The cells and output columns RETURNING adds beside the table's own.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::{ColumnSchema, Value};

use super::Version;
use crate::select::{SYSTEM_COLUMN_TYPES, SYSTEM_COLUMNS};

/// One side's system columns and whole row, or NULLs when it has no row.
pub(super) fn image_cells(
    v: Option<(Version, u64)>,
    table_oid: i64,
    cols: &[ColumnSchema],
    row: &[Value<'static>],
) -> [Value<'static>; 7] {
    let Some((v, xmax)) = v else {
        return core::array::from_fn(|_| Value::Null);
    };
    let fields = cols.iter().map(|c| c.name.clone()).zip(row.iter().cloned());
    [
        Value::Tid(0, v.pos as u32 + 1),
        Value::Xid(v.xmin as u32),
        Value::Xid(xmax as u32),
        Value::Cid(0),
        Value::Cid(0),
        Value::BigInt(table_oid),
        Value::Composite(fields.collect()),
    ]
}

/// A bare system column in the list is named and typed as PG describes
/// it — `ctid` a tid, `xmax` an xid — which `derive_output_columns`
/// cannot do, the name not being in the table's schema.
pub(super) fn name_system_outputs(
    items: &[SelectItem],
    schema_cols: &[ColumnSchema],
    qualifier: &str,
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
                    *col = crate::select::whole_row_projection_schema(&name);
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
