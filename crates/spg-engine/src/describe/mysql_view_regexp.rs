//! The type of regexp_substr and regexp_replace in a MySQL session: a binary
//! string where MySQL gives one, so a view or derived table that reads it
//! holds its bytes. A view's body is typed again from the catalog.

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::mysql_derived::regexp_shape::{Ctx, shape};

/// The type `e` gives, when it is one of the two calls and has a shape.
pub(super) fn pg_type(e: &Expr, cols: &[ColumnSchema]) -> Option<DataType> {
    let Expr::FunctionCall { name, args, .. } = e else {
        return None;
    };
    let column = |c: &ColumnName| crate::describe::columns::column(cols, c);
    let cx = Ctx {
        connection: crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION,
        column: &column,
    };
    shape(name, args, &cx)?.pg_type()
}

/// The columns of a view MySQL made, each such call's typed so.
pub(super) fn retype(select: &SelectStatement, catalog: &Catalog, out: &mut [ColumnSchema]) {
    if select.items.len() != out.len() {
        return;
    }
    let cols = crate::describe::columns::named(catalog, select);
    for (item, col) in select.items.iter().zip(out) {
        if let SelectItem::Expr { expr, .. } = item
            && let Some(ty) = pg_type(expr, &cols)
        {
            col.ty = ty;
        }
    }
}
