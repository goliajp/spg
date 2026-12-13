//! A PL/pgSQL variable's declared type: every value stored in the
//! variable is converted to it, as PostgreSQL's assignment does.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_storage::Value;

use crate::eval::EvalError;

fn type_key(name: &str) -> String {
    alloc::format!("\0type {}", name.to_ascii_lowercase())
}

fn not_null_key(name: &str) -> String {
    alloc::format!("\0not null {}", name.to_ascii_lowercase())
}

fn collate_key(name: &str) -> String {
    alloc::format!("\0collate {}", name.to_ascii_lowercase())
}

/// The locals holding `name`'s declared type, NOT NULL and collation, for
/// a block that declares `name` again to save and put back.
pub(crate) fn keys(name: &str) -> [String; 3] {
    [type_key(name), not_null_key(name), collate_key(name)]
}

/// Record the collation `name` is declared with, refused as PG refuses
/// one that does not exist or a type that has none.
pub(crate) fn declare_collation(
    locals: &mut BTreeMap<String, Value<'_>>,
    name: &str,
    ty: &str,
    collation: Option<&str>,
) -> Result<(), EvalError> {
    let Some(c) = collation else {
        locals.remove(&collate_key(name));
        return Ok(());
    };
    let refused = |sqlstate: &'static str, message: String| EvalError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed(sqlstate),
        message,
    };
    if let Some(t) = crate::conversions::type_name_to_data_type(ty)
        && !crate::collate::is_collatable(&t)
    {
        let shown = crate::conversions::pg_type_name_for_error(t);
        let message = alloc::format!("collations are not supported by type {shown}");
        return Err(refused("42804", message));
    }
    if !crate::collate::is_known(c) {
        return Err(refused(
            "42704",
            crate::collate::unknown_collation_text(c, false),
        ));
    }
    locals.insert(collate_key(name), Value::text(String::from(c)));
    Ok(())
}

/// The variable `name`'s value `lit` as it compares: under the collation
/// it was declared with, if any.
pub(crate) fn collated(
    locals: &BTreeMap<String, Value<'_>>,
    name: &str,
    lit: spg_sql::ast::Expr,
) -> spg_sql::ast::Expr {
    match locals.get(&collate_key(name)) {
        Some(Value::Text(c)) => spg_sql::ast::Expr::Collate {
            expr: alloc::boxed::Box::new(lit),
            collation: String::from(&**c),
            token: spg_sql::ast::SrcToken::NONE,
        },
        _ => lit,
    }
}

/// Record that `name` is declared `ty`, NOT NULL or not. A type SPG does
/// not know as a built-in leaves values as they are.
pub(crate) fn declare(
    locals: &mut BTreeMap<String, Value<'_>>,
    name: &str,
    ty: &str,
    not_null: bool,
) {
    if crate::conversions::type_name_to_data_type(ty).is_some() {
        locals.insert(type_key(name), Value::text(String::from(ty)));
    } else {
        locals.remove(&type_key(name));
    }
    if not_null {
        locals.insert(not_null_key(name), Value::Bool(true));
    } else {
        locals.remove(&not_null_key(name));
    }
}

/// `v` converted to the type `declared` names, when SPG knows it, and held
/// to its length as a column's value is.
pub(crate) fn coerce(declared: &str, v: Value<'static>) -> Result<Value<'static>, EvalError> {
    use spg_storage::DataType;
    let Some(dt) = crate::conversions::type_name_to_data_type(declared) else {
        return Ok(v);
    };
    // an array type holds any number of dimensions; SPG casts only 1-D ones
    let two_d = crate::eval::values::array_len(&v).is_none()
        && crate::eval::values::array_elements(&v).is_some();
    if matches!(v, Value::Null) || two_d && declared.trim_end().ends_with("[]") {
        return Ok(v);
    }
    // a cast to varchar(n) or char(n) would cut the text; assignment
    // refuses what does not fit instead
    let (target, fit) = match dt {
        DataType::Varchar(_) | DataType::Char(_) => ("text", true),
        _ => (declared, false),
    };
    let v = crate::eval::cast::cast_value(v, crate::eval::declared_return_cast_target(target))?;
    if !fit {
        return Ok(v);
    }
    crate::conversions::coerce_value(v, dt, "", 0).map_err(crate::plpgsql::errors::engine_to_eval)
}

/// `v` assigned to a row variable's field `name`, whose type is `declared`
/// and, after a tab, its modifier, which the value is fitted to.
pub(crate) fn coerce_field(
    declared: &str,
    name: &str,
    v: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    let (ty, typmod) = declared.split_once('\t').unwrap_or((declared, "-1"));
    let v = coerce(ty, v)?;
    let typmod: i32 = typmod.parse().unwrap_or(-1);
    let length = u32::try_from(typmod - 4).ok();
    match crate::conversions::type_name_to_data_type(ty) {
        _ if matches!(v, Value::Null) => Ok(v),
        // a length the field's type name does not carry
        Some(spg_storage::DataType::Varchar(_)) if let Some(n) = length => {
            let dt = spg_storage::DataType::Varchar(n);
            crate::conversions::coerce_value(v, dt, name, 0)
                .map_err(crate::plpgsql::errors::engine_to_eval)
        }
        Some(dt) => crate::eval::fit_to_typmod(v, dt, typmod, name),
        None => Ok(v),
    }
}

/// PG's refusal of NULL for a variable declared NOT NULL.
pub(crate) fn null_refused(name: &str) -> EvalError {
    let message =
        alloc::format!("null value cannot be assigned to variable \"{name}\" declared NOT NULL");
    let sqlstate = alloc::borrow::Cow::Borrowed("22004");
    EvalError::Raised { sqlstate, message }
}

/// `cause` as the assignment reports it: PG checks NOT NULL after the
/// expression ran, so that refusal's CONTEXT does not quote the assignment.
pub(crate) fn refusal_context(
    trace: Option<&crate::triggers::Trace<'_>>,
    cause: EvalError,
) -> EvalError {
    if matches!(&cause, EvalError::Raised { sqlstate, .. } if sqlstate == "22004") {
        trace.map(|t| t.text.take());
    }
    cause
}

/// `v` converted to the declared type of the variable `name`; NULL is
/// refused for one declared NOT NULL.
pub(crate) fn coerce_for(
    locals: &BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    if matches!(v, Value::Null) && locals.contains_key(&not_null_key(name)) {
        return Err(null_refused(name));
    }
    match locals.get(&type_key(name)) {
        Some(Value::Text(ty)) => coerce(ty, v),
        _ => Ok(v),
    }
}

/// The type `name` was declared with, when SPG knows it as a built-in.
pub(crate) fn declared<'a>(locals: &'a BTreeMap<String, Value<'_>>, name: &str) -> Option<&'a str> {
    match locals.get(&type_key(name)) {
        Some(Value::Text(ty)) => Some(ty),
        _ => None,
    }
}

/// The variable `name`'s value `v` as an expression of the type it was
/// declared with, where the value alone cannot say it: a timestamptz is an
/// instant (a timestamp is a wall clock), jsonb is not json, varchar not
/// text. `None` for any other type, whose plain literal reads the same.
pub(crate) fn literal(
    locals: &BTreeMap<String, Value<'_>>,
    name: &str,
    v: Value<'static>,
) -> Option<spg_sql::ast::Expr> {
    use spg_storage::DataType as D;
    let ty = declared(locals, name)?;
    let dt = crate::conversions::type_name_to_data_type(ty)?;
    match (&v, dt) {
        (_, D::Timestamptz | D::Json | D::Jsonb | D::Varchar(_) | D::Char(_) | D::Name) => {}
        // an array constructor with no typed element would be inferred as text[]
        (Value::IntArray(items), D::IntArray) if items.iter().all(Option::is_none) => {}
        _ => return None,
    }
    let lit = crate::substitute::value_to_literal_expr_typed(v, Some(dt)).ok()?;
    Some(spg_sql::ast::Expr::Cast {
        expr: alloc::boxed::Box::new(lit),
        target: crate::eval::declared_return_cast_target(ty),
    })
}

/// A call's argument that is a variable holding NULL, as a NULL of the
/// type it was declared with: which function the call reaches depends on
/// it (`num_nulls(i, i)` with an integer `i` reaches a user's
/// `num_nulls(int, int)`, a bare NULL neither), as on PostgreSQL 18.6.
/// `None` for any other argument, or a type whose name does not read back.
pub(crate) fn null_argument(
    locals: &BTreeMap<String, Value<'_>>,
    arg: &spg_sql::ast::Expr,
) -> Option<spg_sql::ast::Expr> {
    let spg_sql::ast::Expr::Column(c) = arg else {
        return None;
    };
    if c.qualifier.is_some() || !matches!(locals.get(&c.name), Some(Value::Null)) {
        return None;
    }
    let dt = crate::conversions::type_name_to_data_type(declared(locals, &c.name)?)?;
    crate::substitute::value_to_literal_expr_typed(Value::Null, Some(dt))
        .ok()
        .filter(|e| matches!(e, spg_sql::ast::Expr::Cast { .. }))
}

/// A RAISE argument that is a timestamptz variable, as text: it prints in
/// the session's zone, which its value alone cannot say.
pub(crate) fn shown_as_text(
    arg: &spg_sql::ast::Expr,
    locals: &BTreeMap<String, Value<'_>>,
) -> Option<spg_sql::ast::Expr> {
    let spg_sql::ast::Expr::Column(c) = arg else {
        return None;
    };
    let ty = declared(locals, &c.name).filter(|_| c.qualifier.is_none())?;
    matches!(
        crate::conversions::type_name_to_data_type(ty),
        Some(spg_storage::DataType::Timestamptz)
    )
    .then(|| spg_sql::ast::Expr::Cast {
        expr: alloc::boxed::Box::new(arg.clone()),
        target: spg_sql::ast::CastTarget::Text,
    })
}

/// The session settings a body's expressions read: its time zone.
pub(crate) fn zone_gucs(locals: &BTreeMap<String, Value<'_>>) -> Option<BTreeMap<String, String>> {
    match locals.get(super::TIME_ZONE) {
        Some(Value::Text(z)) => Some(BTreeMap::from([(
            String::from("timezone"),
            String::from(&**z),
        )])),
        _ => None,
    }
}
