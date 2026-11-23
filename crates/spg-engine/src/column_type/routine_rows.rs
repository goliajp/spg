//! The row type of a projected call of a user function, or of a cast to a
//! table's row type: what a client is told the column is.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, CastTarget, Expr};
use spg_storage::{Catalog, DataType};

pub(super) enum RowOf {
    /// a composite type or a table's row type, by its key
    Typed(String),
    /// `RETURNS TABLE (…)`: a record, each field's type oid and value type
    Record(Vec<(u32, DataType)>),
}

pub(super) fn row_of(cat: &Catalog, expr: &Expr) -> Option<RowOf> {
    match expr {
        Expr::FunctionCall { name, syntax, .. }
            if *syntax != CallSyntax::Catalog && !name.eq_ignore_ascii_case("row") =>
        {
            if !cat.aggregates_on_path(name).is_empty() {
                return None;
            }
            let returns = cat.functions_on_path(name).first()?.returns.clone();
            let r = returns.trim();
            if let Some(cols) = crate::select::returns_table_columns(r) {
                let oid =
                    |t: DataType| u32::try_from(crate::system_catalog::pg_type_oid(t)).unwrap_or(0);
                return Some(RowOf::Record(
                    cols.iter().map(|c| (oid(c.ty), c.ty)).collect(),
                ));
            }
            let ty = r.strip_prefix("SETOF ").unwrap_or(r).trim();
            if let Some((key, false)) = crate::user_type_arrays::resolve_stored_type(cat, ty)
                && cat.composite_types().contains_key(&key)
            {
                return Some(RowOf::Typed(key));
            }
            crate::system_catalog::proc_args::stored_relation(cat, ty).map(RowOf::Typed)
        }
        // a cast to a table's row type names no user type of its own
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } if cat.user_type_key(n).is_none() => {
            crate::system_catalog::row_types::row_type_key(cat, n).map(RowOf::Typed)
        }
        _ => None,
    }
}
