//! The text form of a range type a user declares, as PostgreSQL 18.6 reads
//! it: a bound may be double-quoted, a backslash takes the next character
//! as it is and so does a doubled quote inside quotes, and whatever else is
//! written, whitespace included, is the bound's text; a comma inside quotes
//! or after a backslash is no separator.

use alloc::string::String;

use spg_storage::{RangeSub, Value};

/// A range's text as its parts: `None` for `empty`, else each bound's raw
/// text (empty for an infinite one) and whether it is inclusive. The error
/// is the DETAIL PostgreSQL gives for text that is no range.
pub(crate) fn scan(s: &str) -> Result<Option<((bool, &str), (&str, bool))>, &'static str> {
    let t = s.trim_start();
    // `get` and not `[..5]`: byte 5 may fall inside a multibyte character
    if let Some(after) = t
        .get(..5)
        .filter(|w| w.eq_ignore_ascii_case("empty"))
        .map(|_| &t[5..])
    {
        return if after.trim().is_empty() {
            Ok(None)
        } else {
            Err("Junk after \"empty\" key word.")
        };
    }
    let lower_inc = match t.chars().next() {
        Some('[') => true,
        Some('(') => false,
        _ => return Err("Missing left parenthesis or bracket."),
    };
    let rest = &t[1..];
    let (lower, stop, rest) = bound(rest).ok_or("Unexpected end of input.")?;
    if stop != ',' {
        return Err("Missing comma after lower bound.");
    }
    let (upper, stop, rest) = bound(rest).ok_or("Unexpected end of input.")?;
    if stop == ',' {
        return Err("Too many commas.");
    }
    if !rest.trim().is_empty() {
        return Err("Junk after right parenthesis or bracket.");
    }
    Ok(Some(((lower_inc, lower), (upper, stop == ']'))))
}

/// One bound's raw text, the character that ends it (`,`, `]` or `)`
/// outside quotes) and what follows; `None` when the text ends first.
fn bound(s: &str) -> Option<(&str, char, &str)> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ',' | ']' | ')' if !quoted => return Some((&s[..i], c, &s[i + 1..])),
            _ => {}
        }
    }
    None
}

/// A bound's text without its quotes and escapes; inside quotes a doubled
/// quote is one quote, as the text form writes it.
pub(crate) fn unquote(raw: &str) -> String {
    let (mut out, mut escaped, mut quoted) = (String::with_capacity(raw.len()), false, false);
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            _ if escaped => {
                out.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            '"' if quoted && chars.next_if_eq(&'"').is_some() => out.push('"'),
            '"' => quoted = !quoted,
            _ => out.push(c),
        }
    }
    out
}

/// One bound of a range over `sub`, from its raw text.
pub(crate) fn parse_bound(raw: &str, sub: RangeSub, number: u16) -> Option<Value<'static>> {
    let text = unquote(raw);
    if sub == RangeSub::Enum && crate::stmt_ranges::is_label(number, &text) == Some(false) {
        return None;
    }
    if matches!(
        sub,
        RangeSub::Text
            | RangeSub::TextC
            | RangeSub::Varchar
            | RangeSub::VarcharC
            | RangeSub::Name
            | RangeSub::Enum
    ) {
        return Some(Value::text(text));
    }
    crate::conversions::coerce_value(Value::text(text), sub.element(), "", 0).ok()
}

/// A value cast to the range or multirange type keyed `key`; `None` when
/// `key` is neither.
pub(crate) fn cast(
    cat: &spg_storage::Catalog,
    key: &str,
    v: Value<'static>,
) -> Option<Result<Value<'static>, crate::EvalError>> {
    let (def, multi) = cat.range_type_of(key)?;
    let kind = crate::ddl::range_type::range_kind(def)?;
    let ty = if multi {
        spg_storage::DataType::Multirange(kind)
    } else {
        spg_storage::DataType::Range(kind)
    };
    let same = matches!(&v, Value::Range { kind: k, .. } | Value::Multirange { kind: k, .. } if *k == kind);
    if same || v.is_null() {
        return Some(Ok(v));
    }
    Some(crate::conversions::coerce_value(v, ty, "", 0).map_err(eval_error))
}

pub(crate) fn eval_error(e: crate::EngineError) -> crate::EvalError {
    match e {
        crate::EngineError::Eval(e) => e,
        other => crate::EvalError::TypeMismatch {
            detail: alloc::format!("{other}"),
        },
    }
}

/// Two operands of a range function, a string literal beside a range read
/// as a range of its type, as PostgreSQL resolves an unknown literal there.
pub(crate) fn alike(
    a: &Value<'_>,
    b: &Value<'_>,
) -> Result<(Value<'static>, Value<'static>), crate::EvalError> {
    let as_range = |v: &Value<'_>, kind| match v {
        Value::Text(_) => {
            let ty = spg_storage::DataType::Range(kind);
            crate::conversions::coerce_value(v.clone().into_owned(), ty, "", 0).map_err(eval_error)
        }
        _ => Ok(v.clone().into_owned()),
    };
    match (a, b) {
        (Value::Range { kind, .. }, _) => Ok((a.clone().into_owned(), as_range(b, *kind)?)),
        (_, Value::Range { kind, .. }) => Ok((as_range(a, *kind)?, b.clone().into_owned())),
        _ => Ok((a.clone().into_owned(), b.clone().into_owned())),
    }
}

/// The key of the user range or multirange type `e` is of: a column's, a
/// cast's or a constructor call's, and what `range_agg`, `multirange`,
/// `range_merge` and the range operators make of one.
pub(crate) fn type_of(
    e: &spg_sql::ast::Expr,
    columns: &[spg_storage::ColumnSchema],
    cat: &spg_storage::Catalog,
) -> Option<String> {
    use spg_sql::ast::{BinOp, CastTarget, Expr};
    let named = |n: &str| {
        cat.user_type_key(n)
            .filter(|k| cat.range_type_of(k).is_some())
    };
    // the range type, and its multirange
    let pair = |k: &str| {
        cat.range_type_of(k)
            .map(|(d, _)| (d.name.clone(), d.multirange.clone()))
    };
    match e {
        // a column of an array of the type is no value of it
        Expr::Column(_) if array_column(e, columns) => None,
        Expr::Column(_) => {
            let key = crate::eval::user_type_key_of(e, columns, cat)?;
            cat.range_type_of(&key).map(|_| key)
        }
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => named(n),
        Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
            "range_agg" | "multirange" => Some(pair(&type_of(args.first()?, columns, cat)?)?.1),
            "range_merge" => {
                let k = args.iter().find_map(|a| type_of(a, columns, cat))?;
                Some(pair(&k)?.0)
            }
            _ => named(name),
        },
        Expr::Binary {
            lhs,
            op: BinOp::Add | BinOp::Sub | BinOp::Mul,
            rhs,
        } => type_of(lhs, columns, cat).or_else(|| type_of(rhs, columns, cat)),
        _ => None,
    }
}

/// The key of the user range or multirange type an aggregate `name` of
/// `arg` yields: `range_agg` the multirange of `arg`'s range type, and the
/// aggregates that yield one of their inputs `arg`'s own.
pub(crate) fn agg_type(
    name: &str,
    arg: &spg_sql::ast::Expr,
    columns: &[spg_storage::ColumnSchema],
    cat: &spg_storage::Catalog,
) -> Option<String> {
    let key = type_of(arg, columns, cat)?;
    match name {
        "range_agg" => Some(cat.range_type_of(&key)?.0.multirange.clone()),
        "range_intersect_agg" | "min" | "max" | "any_value" => Some(key),
        _ => None,
    }
}

/// The user range or multirange type `e` is of, and the type its values are.
pub(crate) fn projected(
    e: &spg_sql::ast::Expr,
    columns: &[spg_storage::ColumnSchema],
    cat: &spg_storage::Catalog,
) -> Option<(String, spg_storage::DataType)> {
    let key = type_of(e, columns, cat)?;
    stored(cat, &key).map(|(_, ty)| (key, ty))
}

/// The range type keyed `key` (a multirange's own range type for one) and
/// the type its values are.
pub(crate) fn stored<'c>(
    cat: &'c spg_storage::Catalog,
    key: &str,
) -> Option<(&'c spg_storage::RangeTypeDef, spg_storage::DataType)> {
    let (def, multi) = cat.range_type_of(key)?;
    let kind = crate::ddl::range_type::range_kind(def)?;
    let ty = if multi {
        spg_storage::DataType::Multirange(kind)
    } else {
        spg_storage::DataType::Range(kind)
    };
    Some((def, ty))
}

/// The name `pg_typeof` gives an expression of a user range or multirange
/// type, or an ARRAY[] of one.
pub(crate) fn shown(e: &spg_sql::ast::Expr, ctx: &crate::eval::EvalContext<'_>) -> Option<String> {
    let cat = ctx.catalog?;
    if let spg_sql::ast::Expr::Array(items) = e {
        let key = items.iter().find_map(|i| type_of(i, ctx.columns, cat))?;
        return Some(alloc::format!(
            "{}[]",
            crate::user_type_arrays::typeof_shown(cat, &key)
        ));
    }
    // a bound of a range over an enum is of the enum
    if let spg_sql::ast::Expr::FunctionCall { name, args, .. } = e
        && matches!(name.to_ascii_lowercase().as_str(), "lower" | "upper")
        && let [arg] = args.as_slice()
        && let Some(range) = type_of(arg, ctx.columns, cat)
    {
        let (def, _) = cat.range_type_of(&range)?;
        return Some(crate::user_type_arrays::typeof_shown(
            cat,
            def.subtype_type.as_deref()?,
        ));
    }
    let key = type_of(e, ctx.columns, cat)?;
    Some(crate::user_type_arrays::typeof_shown(cat, &key))
}

/// Whether `name` calls the constructor of a user range or multirange type.
pub(crate) fn constructs(cat: &spg_storage::Catalog, name: &str) -> bool {
    cat.user_type_key(name)
        .is_some_and(|k| cat.range_type_of(&k).is_some())
}

/// Each element of an array whose elements are kept as text (ranges,
/// multiranges, cidr, name and the like) as its value; `None` for any
/// other value, or an element its type does not read.
#[must_use]
pub fn array_items(v: &Value<'_>) -> Option<alloc::vec::Vec<Option<Value<'static>>>> {
    let Value::ElemArray(e, items) = v else {
        return None;
    };
    // a bit element was held to its length when written
    let ty = match e {
        spg_storage::ArrayElem::Bit => spg_storage::DataType::BitVarying(0),
        _ => e.scalar(),
    };
    let read =
        |s: &String| crate::conversions::coerce_value(Value::text(s.clone()), ty, "", 0).ok();
    items
        .iter()
        .map(|i| i.as_ref().map(read).map_or(Some(None), |r| r.map(Some)))
        .collect()
}

/// Whether `e` is a column holding an array (of a user's range type).
fn array_column(e: &spg_sql::ast::Expr, columns: &[spg_storage::ColumnSchema]) -> bool {
    let spg_sql::ast::Expr::Column(c) = e else {
        return false;
    };
    (columns.iter().find(|col| col.name == c.name))
        .is_some_and(|col| matches!(col.ty, spg_storage::DataType::ElemArray(_)))
}
