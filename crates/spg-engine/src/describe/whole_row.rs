//! Composites a select list names whole: a table's row, and a field of a
//! composite column.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

/// The type of `field` of a composite column, of a table's row, or of the
/// record a function returns.
pub(super) fn field_type(
    base: &Expr,
    field: &str,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<DataType> {
    // `(row(a, b)).f2` is of the type of `b`
    if let Expr::FunctionCall { name, args, .. } = base
        && name.eq_ignore_ascii_case("row")
        && let Some(i) = field
            .strip_prefix('f')
            .and_then(|n| n.parse::<usize>().ok())
    {
        let arg = args.get(i.checked_sub(1)?)?;
        return super::describe_expr_in(arg, cols, cat).map(|s| s.ty);
    }
    // an element of an array of rows is a row: `(array_agg(c))[1]`
    if let Expr::ArraySubscript { target, .. } = base {
        return field_type(row_element(target)?, field, cols, cat);
    }
    if let Expr::FunctionCall { name, args, .. } = base {
        let cols = crate::table_fn_shape::record_columns(name, args, cat?, cols)?;
        return cols.into_iter().find(|c| c.name == field).map(|c| c.ty);
    }
    let Expr::Column(c) = base else {
        return None;
    };
    let key = cols
        .iter()
        .find(|k| k.name == c.name)?
        .user_composite_type
        .as_deref()?;
    let cat = cat?;
    if let Some(def) = cat.composite_types().get(key) {
        return def
            .fields
            .iter()
            .find(|(n, _)| n == field)
            .map(|(_, ty)| *ty);
    }
    let t = cat.get(key)?;
    t.schema()
        .columns
        .iter()
        .find(|k| k.name == field)
        .map(|k| k.ty)
}

/// The row an array of rows is built from: `ARRAY[r, …]`, `array_agg(r)`.
fn row_element(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Array(items) => items.first(),
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("array_agg") => {
            args.first()
        }
        Expr::AggregateOrdered { call, .. } => row_element(call),
        // a column of an array of a row type types its elements by that type
        Expr::Column(_) => Some(e),
        _ => None,
    }
}

/// A bare item naming the one table of the FROM as a whole row: its row
/// type, held as the JSON a composite is stored as.
pub(super) fn items(
    s: &SelectStatement,
    ns: &[ColumnSchema],
    catalog: &Catalog,
    mut out: Vec<ColumnSchema>,
) -> Vec<ColumnSchema> {
    let Some(from) = s.from.as_ref().filter(|f| f.joins.is_empty()) else {
        return out;
    };
    let t = &from.primary;
    let named = t
        .alias
        .as_deref()
        .unwrap_or(spg_sql::namespace::bare_of(&t.name));
    // a system catalog is read under the name it is materialised as
    let is_catalog =
        |n: &str| crate::system_catalog::catalog_relation_columns(n, catalog).is_some();
    let system = t.name.strip_prefix("__spg_").filter(|n| is_catalog(n));
    if out.len() != s.items.len() || (catalog.get(&t.name).is_none() && system.is_none()) {
        return out;
    }
    for (item, col) in s.items.iter().zip(out.iter_mut()) {
        let SelectItem::Expr { expr, .. } = item else {
            continue;
        };
        let whole = |c: &spg_sql::ast::ColumnName| {
            c.qualifier.is_none() && c.name == named && !ns.iter().any(|n| n.name == c.name)
        };
        if let Some(array) = holds_rows(expr, &whole) {
            col.ty = if array {
                DataType::TextArray
            } else {
                DataType::Jsonb
            };
            col.user_composite_type = Some(alloc::string::String::from(system.unwrap_or(&t.name)));
        }
    }
    out
}

/// Whether `e` is the whole row `whole` names (`false`) or an array of such
/// rows (`true`): `ARRAY[t]`, `array_agg(t)`; an element of one is a row.
fn holds_rows(e: &Expr, whole: &dyn Fn(&spg_sql::ast::ColumnName) -> bool) -> Option<bool> {
    let all = |items: &[Expr]| {
        !items.is_empty()
            && items
                .iter()
                .all(|i| matches!(i, Expr::Column(c) if whole(c)))
    };
    match e {
        Expr::Column(c) => whole(c).then_some(false),
        Expr::Array(items) => all(items).then_some(true),
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("array_agg") => {
            all(args).then_some(true)
        }
        Expr::AggregateOrdered { call, .. } => holds_rows(call, whole),
        Expr::ArraySubscript { target, .. } => (holds_rows(target, whole)?).then_some(false),
        _ => None,
    }
}

/// A system catalog's columns, by its name or the one it is materialised as.
pub(super) fn catalog_columns(cat: &Catalog, name: &str) -> Option<Vec<ColumnSchema>> {
    let bare = name.strip_prefix("__spg_").unwrap_or(name);
    crate::system_catalog::catalog_relation_columns(bare, cat)
}
