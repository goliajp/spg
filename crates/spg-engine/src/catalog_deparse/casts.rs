//! A cast as PostgreSQL 18.6's deparse writes it: the type by its
//! canonical name (`double precision`, `character varying(3)`,
//! `timestamp without time zone`), a cast that changes nothing left out,
//! and a cast constant as the analysis leaves it (`true`, `1.5`,
//! `'2020-01-01 00:00:00+00'::timestamp with time zone`).

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{DataType, Value};

use super::{Ctx, Parent, render_at, wrap};

/// `target` by the name PostgreSQL's deparse gives it.
pub(crate) fn canonical(target: &CastTarget) -> String {
    let written = format!("{target}");
    let lower = written.to_ascii_lowercase();
    let (base, arrays) = match lower.find("[]") {
        Some(i) => (&lower[..i], &lower[i..]),
        None => (lower.as_str(), ""),
    };
    let (name, mods) = match base.find('(') {
        Some(i) => (base[..i].trim(), &base[i..]),
        None => (base.trim(), ""),
    };
    let zoned = |b: &str, with: bool| {
        format!(
            "{b}{mods} {} time zone",
            if with { "with" } else { "without" }
        )
    };
    let named = match name {
        "int" | "int4" | "integer" => String::from("integer"),
        "int8" | "bigint" => String::from("bigint"),
        "int2" | "smallint" => String::from("smallint"),
        "float8" | "float" | "double precision" => String::from("double precision"),
        "float4" | "real" => String::from("real"),
        "bool" | "boolean" => String::from("boolean"),
        "varchar" | "character varying" => format!("character varying{mods}"),
        "char" | "character" if mods.is_empty() => String::from("character(1)"),
        "char" | "character" => format!("character{mods}"),
        "decimal" | "numeric" => format!("numeric{mods}"),
        "varbit" | "bit varying" => format!("bit varying{mods}"),
        "timestamptz" => zoned("timestamp", true),
        "timestamp" => zoned("timestamp", false),
        "timetz" => zoned("time", true),
        "time" => zoned("time", false),
        // a `B'1'` literal keeps its length, which only the quoted name says
        "__bit_literal" => String::from("\"bit\""),
        "text" => String::from("text"),
        // an array the parser spells `mood_array`, its element named as alone
        _ if arrays.is_empty() && written.ends_with("_array") => {
            let elem = &written[..written.len() - "_array".len()];
            return format!("{}[]", canonical(&CastTarget::Named(String::from(elem))));
        }
        // a type of its own spelling (`text`, `date`, a user type)
        _ => return written,
    };
    format!("{named}{arrays}")
}

/// Whether casting `inner` to `ty` changes nothing PostgreSQL would keep:
/// a column or a call already of exactly that type. An enum column is held
/// as `text`, so its cast to `text` still converts (`(m)::text`).
fn changes_nothing(inner: &Expr, ty: &str, cx: &Ctx<'_>) -> bool {
    let whole_row = matches!(inner, Expr::Column(c) if c.token.is_whole_row());
    !whole_row
        && !enum_column(inner, cx)
        && matches!(inner, Expr::Column(_) | Expr::FunctionCall { .. })
        && !ty.contains(['(', '['])
        && crate::eval::cast::interval::typmod(ty).is_none()
        && crate::conversions::type_name_to_data_type(ty)
            .is_some_and(|t| crate::describe::describe_expr_type(inner, cx.cols) == Some(t))
}

fn enum_column(inner: &Expr, cx: &Ctx<'_>) -> bool {
    let Expr::Column(c) = inner else { return false };
    (cx.cols.iter()).any(|k| k.name == c.name && k.user_enum_type.is_some())
}

/// A string constant cast to `ty`, as PostgreSQL's analysis leaves it: an
/// integer or a numeric bare unless negative, a boolean bare, a time in its
/// own spelling. A
/// `timestamptz` keeps the text written: PostgreSQL prints it in the zone
/// of the session that made the view, which the stored source does not
/// record.
pub(super) fn constant(lit: &str, ty: &str) -> String {
    let read = |t: DataType| {
        crate::conversions::coerce_value(Value::text(String::from(lit)), t, "", 0).ok()
    };
    let bare = match ty {
        "integer" => read(DataType::Int).map(|v| crate::eval::value_to_text(&v)),
        // a numeric without a point would read back as an integer
        "numeric" => read(DataType::Numeric {
            precision: 0,
            scale: 0,
        })
        .map(|v| crate::eval::value_to_text(&v))
        .filter(|v| v.contains('.')),
        "boolean" => match read(DataType::Bool) {
            Some(Value::Bool(b)) => Some(String::from(if b { "true" } else { "false" })),
            _ => None,
        },
        _ => None,
    };
    if let Some(v) = bare.filter(|v| !v.starts_with('-')) {
        return v;
    }
    let shown = match ty {
        "timestamp without time zone" => read(DataType::Timestamp),
        // a text search value in the form its output gives
        "tsquery" => crate::eval::cast::cast_value(
            Value::text(String::from(lit)),
            spg_sql::ast::CastTarget::TsQuery,
        )
        .ok(),
        "tsvector" => read(DataType::TsVector),
        // an array in the form its output gives (`'{ 1, "2"}'` is `'{1,2}'`)
        // (an extension's type qualified as the path needs: `public.vector[]`)
        t if t.ends_with("[]") => {
            let bare = t.rsplit_once('.').map_or(t, |(_, b)| b);
            crate::conversions::type_name_to_data_type(bare).and_then(read)
        }
        // a qualified interval in the value its fields leave (`'00:05:00'::interval minute`)
        _ => crate::eval::cast::interval::typmod(ty).and_then(|t| {
            crate::eval::cast::interval::cast(Value::text(String::from(lit)), t).ok()
        }),
    }
    .map_or_else(
        || super::literals::normalise_constant(lit, ty),
        |v| crate::eval::value_to_text(&v),
    );
    format!("'{}'::{ty}", shown.replace('\'', "''"))
}

/// `e`, the cast of `inner` to `target`, as the deparse writes it.
pub(super) fn render(
    e: &Expr,
    inner: &Expr,
    target: &CastTarget,
    cx: &Ctx<'_>,
    parent: Parent,
) -> String {
    let mut ty = canonical(target);
    if let Some(q) = cx
        .cat
        .and_then(|c| crate::ddl::extension_names::type_shown(c, &ty))
    {
        ty = q;
    }
    match inner {
        Expr::Literal(spg_sql::ast::Literal::String(lit)) => return constant(lit, &ty),
        Expr::Literal(spg_sql::ast::Literal::Null) => return format!("NULL::{ty}"),
        // an empty ARRAY[] takes its type from the cast, which it keeps bare
        Expr::Array(items) if items.is_empty() => return format!("ARRAY[]::{ty}"),
        _ => {}
    }
    if let Some(folded) = number_of_its_type(inner, &ty) {
        return folded;
    }
    if let Some(row) = row_of_type(inner, target, cx) {
        return row;
    }
    if super::domains::is_own_domain(inner, &ty, cx) {
        return format!("{inner}");
    }
    if changes_nothing(inner, &ty, cx) {
        return render_at(inner, cx, parent);
    }
    if cx.pretty && matches!(inner, Expr::Column(_)) {
        // a domain column is cast from itself, not from its base type
        format!("{inner}::{ty}")
    } else if cx.pretty {
        // the pretty form leaves the operand bare, as PG does (`b::text`
        // against the plain `(b)::text`)
        wrap(
            format!("{}::{ty}", render_at(inner, cx, Parent::Compare)),
            cx,
            e,
            parent,
        )
    } else {
        // a column is cast from itself, a domain one too; anything else as the deparse writes it
        match inner {
            Expr::Column(_) => format!("({inner})::{ty}"),
            _ => format!("({})::{ty}", super::render(inner, cx)),
        }
    }
}

/// `ROW(…)` cast to a composite or a table's row type, as the analysis
/// leaves it, with the cast: each field taken to its field's type, written bare where it
/// already is that type, and the row itself unparenthesised.
fn row_of_type(inner: &Expr, target: &CastTarget, cx: &Ctx<'_>) -> Option<String> {
    let Expr::FunctionCall { name, args, .. } = inner else {
        return None;
    };
    let CastTarget::Named(written) = target else {
        return None;
    };
    let cat = cx.cat.or(cx.view)?;
    // a stored expression names the type by its key, `public`'s bare
    let comp = crate::plpgsql::row_types::stored_row_type(cat, written)?;
    let key = crate::system_catalog::proc_args::stored_relation(cat, written).or_else(|| {
        let (key, _) = crate::user_type_arrays::resolve_stored_type(cat, written)?;
        Some(key)
    })?;
    // the type as the path reaches it: `public.gd` where no path is set
    let shown = crate::user_type_arrays::typeof_shown(cat, &key);
    if !name.eq_ignore_ascii_case("row") || comp.fields.len() != args.len() {
        return None;
    }
    let field = |(a, (_, t)): (&Expr, &(String, DataType))| {
        let tn = crate::conversions::pg_type_name_for_error(*t);
        match a {
            Expr::Literal(spg_sql::ast::Literal::String(lit)) => constant(lit, &tn),
            Expr::Literal(spg_sql::ast::Literal::Null) => format!("NULL::{tn}"),
            _ if crate::describe::describe_expr_type(a, cx.cols) == Some(*t) => {
                super::render(a, cx)
            }
            _ if cx.pretty => format!("{}::{tn}", render_at(a, cx, Parent::Compare)),
            _ => format!("({})::{tn}", super::render(a, cx)),
        }
    };
    let fields: alloc::vec::Vec<String> = args.iter().zip(&comp.fields).map(field).collect();
    Some(format!("ROW({})::{shown}", fields.join(", ")))
}

/// A number constant cast to its own type, which the analysis folds into a
/// constant: an integer to `integer` and a decimal to `numeric` bare, a
/// decimal to a sized numeric with that size, `1.5::numeric(4,1)`.
fn number_of_its_type(inner: &Expr, ty: &str) -> Option<String> {
    use spg_sql::ast::Literal;
    match inner {
        Expr::Literal(Literal::Integer(n)) if ty == "integer" && i32::try_from(*n).is_ok() => {
            Some(format!("{n}"))
        }
        Expr::Literal(Literal::Float(_) | Literal::Numeric { .. } | Literal::NumericBig(_)) => {
            let shown = crate::default_text::number(inner);
            let bare = !shown.starts_with('\'');
            match ty {
                "numeric" if bare => Some(shown),
                _ if bare && ty.starts_with("numeric(") => Some(format!("{shown}::{ty}")),
                _ => None,
            }
        }
        _ => None,
    }
}
