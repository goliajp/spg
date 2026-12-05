//! The field types a client is told for an anonymous record, `ROW(...)`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass};

/// `unknown`, what a string or NULL constant stays inside a record.
const UNKNOWN: u32 = 705;
/// `record`, an anonymous record nested in another.
pub(crate) const RECORD: u32 = 2249;
/// `record[]`.
pub(crate) const RECORD_ARRAY: u32 = 2287;

/// Records a client is told of: an anonymous one's field types (none when
/// its values alone tell them), or a row type by its key.
pub(crate) enum Of {
    Fields(Vec<(u32, DataType)>),
    Type(String),
}

/// The record type `expr` yields, and whether it is an array of them.
pub(crate) fn of(cat: Option<&Catalog>, expr: &Expr, cols: &[ColumnSchema]) -> Option<(Of, bool)> {
    let of = |e: &Expr| of(cat, e, cols);
    let any = |args: &[Expr]| args.iter().find_map(of);
    match expr {
        Expr::Array(items) => any(items).map(|(r, _)| (r, true)),
        Expr::ArraySubscript { target, .. } => {
            of(target).and_then(|(r, array)| array.then_some((r, false)))
        }
        Expr::ArraySlice { target, .. } => of(target),
        Expr::Binary {
            lhs,
            op: BinOp::Concat,
            rhs,
        } => of(lhs).or_else(|| of(rhs)).map(|(r, _)| (r, true)),
        Expr::Cast {
            expr,
            target: CastTarget::Named(n),
        } if n.eq_ignore_ascii_case("record") => {
            of(expr).or_else(|| Some((Of::Fields(Vec::new()), false)))
        }
        Expr::Cast {
            expr,
            target: CastTarget::Named(n),
        } if n.eq_ignore_ascii_case("record_array") => {
            of(expr).or_else(|| Some((Of::Fields(Vec::new()), true)))
        }
        // a row of a composite type of its own
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => {
            let key = cat?.user_type_key(n)?;
            cat?.composite_types()
                .contains_key(&key)
                .then_some((Of::Type(key), false))
        }
        Expr::AggregateOrdered { call, .. } => of(call),
        Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
            "row" => Some((
                Of::Fields(args.iter().map(|a| field(cat, a, cols)).collect()),
                false,
            )),
            "array_agg" | "array_append" | "array_prepend" => any(args).map(|(r, _)| (r, true)),
            "array_cat" | "array_remove" | "array_replace" | "trim_array" | "coalesce"
            | "nullif" | "greatest" | "least" | "max" | "min" => any(args),
            "unnest"
                if let [arg] = args.as_slice()
                    && crate::describe::srf_types::is_tsvector(arg, cols, cat) =>
            {
                Some((Of::Fields(crate::fts::unnest_record_fields()), false))
            }
            "unnest" => any(args).map(|(r, _)| (r, false)),
            _ => None,
        },
        // `ARRAY(subquery)`, an array of what its one column holds
        Expr::ScalarSubquery(sel) if crate::subquery::array_literal::is_array_subquery(sel) => {
            let inner = sel.from.as_ref()?.primary.lateral_subquery.as_deref()?;
            let typing = crate::describe_sample::Typing::Static;
            let cols = crate::describe::describe_select_columns(inner, cat?, typing, &[], 0);
            let col = cols.first()?;
            let record = (col.record_fields.clone().map(Of::Fields))
                .or_else(|| col.user_composite_type.clone().map(Of::Type))?;
            Some((record, true))
        }
        Expr::Column(c) => {
            let col = cols.iter().find(|col| col.name == c.name)?;
            let array = crate::conversions::array_element_type(col.ty).is_some();
            let record = (col.record_fields.clone().map(Of::Fields))
                .or_else(|| col.user_composite_type.clone().map(Of::Type))?;
            Some((record, array))
        }
        _ => None,
    }
}

/// What a client is told of the records `expr` yields, set in `out`;
/// whether it yields any.
pub(super) fn told(
    out: &mut super::ProjectedUserType,
    cat: Option<&Catalog>,
    expr: &Expr,
    cols: &[ColumnSchema],
) -> bool {
    // a column of a composite type is told of by its own
    if let Expr::Column(c) = expr {
        let col = cols.iter().find(|col| col.name == c.name);
        let Some(col) = col.filter(|c| c.record_fields.is_some()) else {
            return false;
        };
        out.record_fields.clone_from(&col.record_fields);
        out.stored_as = Some(col.ty);
        return true;
    }
    let Some((record, array)) = of(cat, expr, cols) else {
        return false;
    };
    let stored = if array {
        DataType::TextArray
    } else {
        DataType::Jsonb
    };
    match record {
        Of::Fields(fields) => {
            out.record_fields = Some(fields);
            out.stored_as = array.then_some(stored);
        }
        Of::Type(key) => {
            out.composite_type = Some(key);
            out.stored_as = Some(stored);
        }
    }
    true
}

fn field(cat: Option<&Catalog>, arg: &Expr, cols: &[ColumnSchema]) -> (u32, DataType) {
    match arg {
        Expr::Literal(Literal::String(_) | Literal::Null) => (UNKNOWN, DataType::Text),
        Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("row") => {
            (RECORD, DataType::Text)
        }
        _ => {
            let user = super::projected_user_type(cat, arg, cols);
            let ty = user
                .stored_as
                .or_else(|| crate::describe::describe_expr_in(arg, cols, cat).map(|s| s.ty))
                .unwrap_or(DataType::Text);
            let key = user.enum_type.or(user.domain_type).or(user.composite_type);
            let oid = key
                .and_then(|k| cat?.oid_of(OidClass::Type, &k))
                .unwrap_or_else(|| {
                    u32::try_from(crate::system_catalog::pg_type_oid(ty)).unwrap_or(0)
                });
            (oid, ty)
        }
    }
}
