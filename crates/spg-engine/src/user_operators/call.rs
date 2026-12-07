//! Calling a user operator where an expression uses it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType, FunctionDef, OperatorDef, Row, Value};

use super::symbol;
use crate::default_text::{Arg, user_call_args::arg_kind};
use crate::eval::{EvalContext, EvalError};
use crate::user_casts::shown;

/// The type an operand is of, as an operator keys it; `None` for an
/// untyped string literal or NULL, which takes the operator's type.
fn operand_type(e: &Expr, v: &Value<'_>, ctx: &EvalContext<'_>) -> Option<String> {
    let cat = ctx.catalog?;
    // a user type's key; an extension's type is named by its value below
    if let Some(key) = super::declared_user_type(e, ctx).and_then(|n| cat.user_type_key(n)) {
        return Some(key);
    }
    if matches!(
        e,
        Expr::Literal(spg_sql::ast::Literal::String(_) | spg_sql::ast::Literal::Null)
    ) {
        return None;
    }
    let ty = crate::describe::describe_expr_type(e, ctx.columns).or_else(|| v.data_type())?;
    Some(crate::conversions::pg_type_name_for_error(ty))
}

fn operator_with_types<'a>(
    cat: &'a Catalog,
    name: &str,
    fits: impl Fn(&str, &str) -> bool,
) -> Option<&'a OperatorDef> {
    cat.operators_named(name)
        .into_iter()
        .find(|((_, l, r), def)| !def.function.is_empty() && fits(l, r))
        .map(|(_, def)| def)
}

pub(crate) fn prefix_function<'a>(
    cat: &'a Catalog,
    name: &str,
    operand: &Expr,
    columns: &[ColumnSchema],
) -> Option<&'a FunctionDef> {
    let operand = arg_kind(operand, columns, cat)?;
    let def = operator_with_types(cat, name, |left, right| {
        left.is_empty()
            && match operand {
                Arg::Unknown => true,
                Arg::Known(oid) => oid == crate::user_casts::type_oid(cat, right),
            }
    })?;
    cat.function_by_key(&def.function)
}

pub(crate) fn binary_builtin_type(
    cat: &Catalog,
    name: &str,
    left: &Expr,
    right: &Expr,
    columns: &[ColumnSchema],
) -> Option<DataType> {
    if !cat.has_user_operators() {
        return None;
    }
    let fits = |arg, ty: &str| match arg {
        Arg::Unknown => true,
        Arg::Known(oid) => oid == crate::user_casts::type_oid(cat, ty),
    };
    let left = arg_kind(left, columns, cat)?;
    let right = arg_kind(right, columns, cat)?;
    let def = operator_with_types(cat, name, |l, r| {
        !l.is_empty() && fits(left, l) && fits(right, r)
    })?;
    (def.function == super::builtin::INT4PL_KEY).then_some(super::builtin::INT4PL_RESULT)
}

/// `left op right` (or `op right`) by the user operator its name and its
/// operands' types reach.
#[inline(never)]
pub(crate) fn eval(
    name: &str,
    left: Option<&Expr>,
    right: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    // a statement bound before it ran has these already (see `extension_spelling`)
    let typed = |e: &Expr| crate::describe::describe_expr_type(e, ctx.columns);
    // with no catalog at hand (a default, a generated column) no operand
    // can be of an extension's type, and `pg_catalog.op` is the built-in
    let builtin = match ctx.catalog {
        Some(cat) => super::extension_spelling::builtin_for(cat, name, left, right, &typed),
        None => super::extension_spelling::catalog_builtin(name, left, right),
    };
    if let Some(builtin) = builtin {
        return crate::eval::eval_expr(&builtin, row, ctx);
    }
    let lv = left
        .map(|e| crate::eval::eval_expr(e, row, ctx))
        .transpose()?;
    let rv = crate::eval::eval_expr(right, row, ctx)?;
    // hstore's own prefix operators: `%%` its array, `%#` its matrix
    if left.is_none() && matches!(rv, Value::Hstore(_)) {
        let as_fn = match name {
            "%%" => Some("hstore_to_array"),
            "%#" => Some("hstore_to_matrix"),
            _ => None,
        };
        if let Some(answer) =
            as_fn.and_then(|f| crate::eval::hstore_ops::call(f, core::slice::from_ref(&rv)))
        {
            return answer;
        }
    }
    // hstore's `record #= hstore`, populate_record by another name
    if let (Some(base), Some(bv), "#=") = (left, lv.clone(), name)
        && let Some(v) = crate::eval::hstore_record::populate_record(base, bv, rv.clone(), ctx)?
    {
        return Ok(v);
    }
    // pgvector's `<+>`, `<~>` and `<%>`, which the grammar does not know
    if let (Some(le), Some(l)) = (left, &lv)
        && let Some(answer) = crate::eval::pgvector::operator(name, l, &rv)
            .or_else(|| crate::eval::pgvector::operator_beside(name, (le, l), (right, &rv)))
    {
        return answer;
    }
    let lt = left
        .zip(lv.as_ref())
        .and_then(|(e, v)| operand_type(e, v, ctx));
    let rt = operand_type(right, &rv, ctx);
    // `OPERATOR(s.===)` is named with the schema it was written with
    let written = if spg_sql::namespace::is_qualified(name) {
        alloc::format!("{}.{}", spg_sql::namespace::schema_of(name), symbol(name))
    } else {
        String::from(symbol(name))
    };
    let missing = |cat: Option<&spg_storage::Catalog>| {
        let show = |t: &Option<String>| {
            t.as_deref().map_or_else(
                || String::from("unknown"),
                |t| cat.map_or_else(|| String::from(t), |c| shown(c, t)),
            )
        };
        let (detail, hint) = match left {
            Some(_) => (
                alloc::format!("{} {written} {}", show(&lt), show(&rt)),
                "No operator matches the given name and argument types. You might need to add explicit type casts.",
            ),
            None => (
                alloc::format!("{written} {}", show(&rt)),
                "No operator matches the given name and argument type. You might need to add an explicit type cast.",
            ),
        };
        EvalError::TypeMismatch {
            detail: alloc::format!("operator does not exist: {detail}\nHINT:  {hint}"),
        }
    };
    let Some(cat) = ctx.catalog else {
        return Err(missing(None));
    };
    let schema = spg_sql::namespace::schema_of(name);
    if spg_sql::namespace::is_qualified(name) && !cat.schema_exists(schema) {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("schema \"{schema}\" does not exist"),
        });
    }
    let fits = |want: &str, got: &Option<String>| got.as_deref().is_none_or(|g| g == want);
    let def = operator_with_types(cat, name, |l, r| {
        fits(r, &rt)
            && match left {
                Some(_) => !l.is_empty() && fits(l, &lt),
                None => l.is_empty(),
            }
    })
    .ok_or_else(|| missing(Some(cat)))?;
    let args: Vec<Value<'static>> = lv.into_iter().chain([rv]).collect();
    if def.function == super::builtin::INT4PL_KEY {
        return super::builtin::call(&args)?.ok_or_else(|| missing(Some(cat)));
    }
    let f = cat
        .function_by_key(&def.function)
        .ok_or_else(|| missing(Some(cat)))?;
    let constant = left
        .into_iter()
        .chain([right])
        .all(crate::eval::functions::sql_frame::is_constant_arg);
    crate::eval::functions::sql_frame::with_constant_args(constant, || {
        crate::eval::functions::call_user_function(f, &args, ctx)
    })
}
