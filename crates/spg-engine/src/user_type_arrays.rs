//! Arrays of user types (`mood[]`, `posint[]`, `pair[]`). Their values are
//! ordinary arrays: an enum's labels as text, a domain's base values, a
//! composite's records in their text form `(1,x)`. What makes one an array
//! of the user type is the type the column, cast or argument declares.

use alloc::string::String;

use spg_storage::{Catalog, ColumnSchema, DataType, Value};

use spg_sql::ast::{CastTarget, Expr};

use crate::EngineError;
use crate::eval::EvalError;

mod unnested;
pub(crate) use unnested::unnested;

/// The user type a column holds, by key, and whether it holds an array of
/// it. A domain whose own base type is an array is not an array of it.
pub(crate) fn column_user_type<'c>(
    cat: &Catalog,
    col: &'c ColumnSchema,
) -> Option<(&'c str, bool)> {
    let is_array = crate::conversions::array_element_type(col.ty).is_some();
    // a domain over a row type is the domain
    if let Some(k) = col.user_domain_type.as_deref()
        && col.user_composite_type.is_some()
    {
        return Some((k, false));
    }
    if let Some(k) = col.user_composite_type.as_deref() {
        let relation = || cat.get(k).is_some() || cat.view(k).is_some();
        return (cat.composite_types().contains_key(k) || relation()).then_some((k, is_array));
    }
    if let Some(k) = col.user_enum_type.as_deref() {
        return cat.enum_types().contains_key(k).then_some((k, is_array));
    }
    if let Some(k) = col.user_range_type.as_deref() {
        let array = matches!(col.ty, DataType::ElemArray(_));
        return cat.range_type_of(k).map(|_| (k, array));
    }
    let k = col.user_domain_type.as_deref()?;
    let base = cat.domain_types().get(k)?.base_type;
    Some((k, is_array && col.ty != base))
}

/// The array type whose elements are `elem`.
pub(crate) fn array_of(elem: DataType) -> Option<DataType> {
    use DataType as D;
    const ARRAYS: [DataType; 24] = [
        D::TextArray,
        D::IntArray,
        D::BigIntArray,
        D::OidArray,
        D::SmallIntArray,
        D::FloatArray,
        D::NumericArray,
        D::BoolArray,
        D::DateArray,
        D::TimestampArray,
        D::TimestamptzArray,
        D::IntervalArray,
        D::UuidArray,
        D::JsonbArray,
        D::BytesArray,
        D::MoneyArray,
        D::VarcharArray,
        D::CharArray,
        D::RealArray,
        D::TimeArray,
        D::TimeTzArray,
        D::InetArray,
        D::XmlArray,
        D::JsonArray,
    ];
    if elem == D::Json {
        return Some(D::JsonArray);
    }
    if elem == D::Name {
        return Some(D::ElemArray(spg_storage::ArrayElem::Name));
    }
    ARRAYS
        .into_iter()
        .find(|a| {
            crate::conversions::array_element_type(*a)
                .is_some_and(|e| core::mem::discriminant(&e) == core::mem::discriminant(&elem))
        })
        // or one kept as its elements' text (`bit[]`, `point[]`, a range's)
        .or_else(|| spg_storage::ArrayElem::array_of(elem))
}

/// The user type a written type name reaches, by key, and whether the name
/// is its array's: `mood[]`, `_mood`, or `mood_array`, the parser's
/// spelling of `mood[]`; a table's or view's array type too. A type of the
/// exact name wins.
pub(crate) fn resolve_type_name(cat: &Catalog, written: &str) -> Option<(String, bool)> {
    // a written `public.` names public's type, not the search path's
    let key = |name: &str| cat.user_type_key(&spg_sql::namespace::written_key_from_text(name));
    if let Some(k) = key(written) {
        return Some((k, false));
    }
    let key = |name: &str| {
        key(name).or_else(|| {
            let rel = crate::system_catalog::row_types::row_type_key(cat, name)?;
            cat.array_type_oid(&rel).map(|_| rel)
        })
    };
    if let Some(stem) = written
        .strip_suffix("[]")
        .or_else(|| written.strip_suffix("_array"))
    {
        return key(stem.trim_end()).map(|k| (k, true));
    }
    let (schema, bare) = written
        .rsplit_once('.')
        .map_or((None, written), |(s, b)| (Some(s), b));
    let elem = bare.strip_prefix('_')?;
    let name = schema.map_or_else(|| String::from(elem), |s| alloc::format!("{s}.{elem}"));
    key(&name).map(|k| (k, true))
}

/// A type name as a signature keeps it: bare for `public`'s type, as its
/// key is, qualified for another schema's; one kept before signatures held
/// keys is found on the search path.
pub(crate) fn resolve_stored_type(cat: &Catalog, word: &str) -> Option<(String, bool)> {
    let public = (!word.contains('.'))
        .then(|| resolve_type_name(cat, &alloc::format!("public.{word}")))
        .flatten();
    public.or_else(|| resolve_type_name(cat, word))
}

/// The OID and display name of a resolved user type or its array.
pub(crate) fn type_identity(cat: &Catalog, key: &str, array: bool) -> Option<(i64, String)> {
    let shown = spg_sql::namespace::display_key(key);
    if array {
        Some((
            i64::from(cat.array_type_oid(key)?),
            alloc::format!("{shown}[]"),
        ))
    } else {
        Some((
            i64::from(cat.oid_of(spg_storage::OidClass::Type, key)?),
            shown,
        ))
    }
}

/// A value assigned to a column of a user type's array, each element as a
/// value of that type.
pub(crate) fn conform(
    cat: Option<&Catalog>,
    col: &ColumnSchema,
    v: Value<'static>,
) -> Result<Value<'static>, EngineError> {
    let v = crate::char_arrays::conform(col, v)?;
    match cat.and_then(|c| Some((c, column_user_type(c, col)?))) {
        // its records were fitted as they were assigned (`normalize_composite_for_column`)
        Some((cat, (key, true))) => match conform_elements(cat, key, v, true) {
            Ok(Value::RecordArray(r)) => Ok(Value::TextArray(crate::record_array::texts(&r))),
            other => other.map_err(EngineError::Eval),
        },
        _ => Ok(v),
    }
}

/// `v::mood[]`: the value as an array of the type stores it, each element
/// a value of the type; records `as_stored` when the array already is one
/// of the type.
pub(crate) fn cast(
    cat: &Catalog,
    key: &str,
    v: Value<'static>,
    as_stored: bool,
) -> Result<Value<'static>, EvalError> {
    let stored = match cat.domain_types().get(key) {
        Some(dom) => array_of(dom.base_type).ok_or_else(|| EvalError::TypeMismatch {
            detail: alloc::format!(
                "arrays of domain {} are not supported",
                spg_sql::namespace::display_key(key)
            ),
        })?,
        None => DataType::TextArray,
    };
    if let Value::RecordArray(_) = v
        && let Some(def) = crate::plpgsql::row_types::composite_def(cat, key)
    {
        return crate::record_array::assigned_of_type(v, &def, cat, as_stored);
    }
    let v = crate::conversions::coerce_value(v, stored, "", 0).map_err(|e| {
        EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        }
    })?;
    conform_elements(cat, key, v, false)
}

/// The name `pg_typeof` gives a cast to a user type's array, a column of
/// one, or a call of a user function returning the type or its array; an
/// element of one of those arrays is of the type.
pub(crate) fn typeof_name(e: &Expr, columns: &[ColumnSchema], cat: &Catalog) -> Option<String> {
    let key = match e {
        Expr::ArraySubscript { target, .. } => {
            let array = typeof_name(target, columns, cat)?;
            return array.strip_suffix("[]").map(String::from);
        }
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => match resolve_type_name(cat, n)? {
            (key, true) => key,
            _ => return None,
        },
        Expr::Column(c) => {
            match column_user_type(cat, columns.iter().find(|col| col.name == c.name)?)? {
                (key, true) => String::from(key),
                _ => return None,
            }
        }
        // a user function declared to return the type or its array
        Expr::FunctionCall { name, .. } => match cat.functions_on_path(name).as_slice() {
            [f] => {
                let r = f.returns.trim();
                // a table's row type, the relation's key
                let relation = || {
                    let rel = crate::system_catalog::proc_args::stored_relation(cat, r)?;
                    Some((rel, false))
                };
                let (key, array) = resolve_stored_type(cat, r).or_else(relation)?;
                let shown = typeof_shown(cat, &key);
                return Some(if array {
                    alloc::format!("{shown}[]")
                } else {
                    shown
                });
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(alloc::format!("{}[]", typeof_shown(cat, &key)))
}

/// A type as `pg_typeof` and `format_type` name it: bare when the search
/// path finds this type by its bare name, else with its schema, `public`
/// included.
pub(crate) fn typeof_shown(cat: &Catalog, key: &str) -> String {
    // a relation's row type, named as regtype names it
    if let Some(shown) = (cat.row_type_oid(key))
        .and_then(|oid| crate::system_catalog::row_types::row_type_name(cat, i64::from(oid)))
    {
        return shown;
    }
    let q = crate::eval::strings::pg_quote_ident;
    let bare = spg_sql::namespace::bare_of(key);
    let held = cat
        .user_type_key(&spg_sql::namespace::written_key(key))
        .is_some();
    // a built-in of the bare name is found first, unless the path lists this schema before it
    let reached = (crate::reg_names::shadows_built_in(cat, key))
        .unwrap_or_else(|| cat.user_type_key(bare).as_deref() == Some(key));
    if !held || reached {
        // a name the catalog does not hold (information_schema's own
        // domains) is shown as it is
        if held { q(bare) } else { String::from(key) }
    } else {
        alloc::format!("{}.{}", q(spg_sql::namespace::schema_of(key)), q(bare))
    }
}

/// Each element of `v` as a value of the user type keyed `key`: an enum
/// label that is one, a domain value its constraints admit, a record in its
/// type's canonical text.
fn conform_elements(
    cat: &Catalog,
    key: &str,
    v: Value<'static>,
    stored: bool,
) -> Result<Value<'static>, EvalError> {
    let shown = spg_sql::namespace::display_key(key);
    if let Some(def) = cat.enum_types().get(key) {
        if let Value::TextArray(items) = &v
            && let Some(bad) = items.iter().flatten().find(|s| !def.labels.contains(s))
        {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("invalid input value for enum {shown}: \"{bad}\""),
            });
        }
        return Ok(v);
    }
    if let Some(dom) = cat.domain_types().get(key) {
        for elem in crate::eval::values::array_elements(&v).unwrap_or_default() {
            crate::eval::apply_domain_constraints(elem, dom, &shown, cat)?;
        }
        return Ok(v);
    }
    let Some(def) = crate::plpgsql::row_types::composite_def(cat, key) else {
        return Ok(v);
    };
    let Value::TextArray(items) = v else {
        return Ok(v);
    };
    if stored {
        crate::record_array::stored_of_type(items, &def, cat)
    } else {
        crate::record_array::of_type(items, &def, cat)
    }
}
