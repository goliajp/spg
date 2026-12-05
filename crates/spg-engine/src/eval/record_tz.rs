//! A record's `timestamptz` fields. A timestamptz is a `Value::Timestamp`
//! whose column type says what it is, and a record's fields have no column
//! type, so a field carries its own as `Value::Timestamptz`: the record then
//! prints it in the session's zone with its offset, as PostgreSQL 18.6 does
//! (`("2020-07-01 21:00:00+09",1)` under Asia/Tokyo, not the UTC clock).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{DataType, Value};

use super::EvalContext;

impl EvalContext<'_> {
    /// The static shape of `e` over this row; the catalog types the fields
    /// of a composite column (`(c).t` is a timestamptz where `t` is one).
    pub(crate) fn describe(&self, e: &Expr) -> Option<crate::describe::ExprShape> {
        crate::describe::describe_expr_in(e, self.columns, self.catalog)
    }

    /// Whether `e` is a timestamptz, which its value alone cannot tell.
    pub(crate) fn is_timestamptz(&self, e: &Expr) -> bool {
        self.describe(e)
            .is_some_and(|s| s.ty == DataType::Timestamptz)
    }
}

/// `v` as a record field of type `ty`.
pub(crate) fn tag(v: Value<'static>, ty: DataType) -> Value<'static> {
    match v {
        Value::Timestamp(t) if ty == DataType::Timestamptz => Value::Timestamptz(t),
        v => v,
    }
}

/// A field's value as it is once taken out of its record.
pub(crate) fn untag(v: Value<'static>) -> Value<'static> {
    match v {
        Value::Timestamptz(t) => Value::Timestamp(t),
        v => v,
    }
}

/// [`untag`] of a borrowed field, for comparing it.
pub(crate) fn untagged<'a>(v: &'a Value<'static>) -> alloc::borrow::Cow<'a, Value<'static>> {
    match v {
        Value::Timestamptz(t) => alloc::borrow::Cow::Owned(Value::Timestamp(*t)),
        v => alloc::borrow::Cow::Borrowed(v),
    }
}

/// The record `row(args…)` built: a field whose argument is a timestamptz
/// expression carries the type.
pub(crate) fn row_of(v: Value<'static>, args: &[Expr], ctx: &EvalContext<'_>) -> Value<'static> {
    let Value::Composite(mut fields) = v else {
        return v;
    };
    for ((_, f), arg) in fields.iter_mut().zip(args) {
        if matches!(f, Value::Timestamp(_)) && ctx.is_timestamptz(arg) {
            *f = tag(core::mem::replace(f, Value::Null), DataType::Timestamptz);
        }
    }
    Value::Composite(fields)
}

/// Whether a timestamptz field is anywhere in `v`.
pub(crate) fn holds_zoned(v: &Value<'_>) -> bool {
    match v {
        Value::Timestamptz(_) => true,
        Value::Composite(fields) => {
            (fields.iter()).any(|(_, f)| matches!(f, Value::TimestamptzArray(_)) || holds_zoned(f))
        }
        Value::RecordArray(items) => items.iter().any(holds_zoned),
        _ => false,
    }
}

/// The text of a record, an array of records or a field, each timestamptz
/// field written by `zoned`.
pub fn zoned_text(v: &Value<'_>, zoned: &dyn Fn(i64) -> String) -> String {
    match v {
        Value::Timestamptz(t) => zoned(*t),
        Value::TimestamptzArray(items) => {
            let mut out = String::from("{");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                match item {
                    Some(t) => super::push_array_element(&mut out, &zoned(*t)),
                    None => out.push_str("NULL"),
                }
            }
            out.push('}');
            out
        }
        Value::RecordArray(items) => {
            let texts: Vec<Option<String>> = (items.iter())
                .map(|v| (!v.is_null()).then(|| zoned_text(v, zoned)))
                .collect();
            super::format_text_array(&texts)
        }
        Value::Composite(fields) => {
            let mut out = String::from("(");
            for (i, (_, fv)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if fv.is_null() {
                    continue;
                }
                let field = match fv {
                    Value::Timestamptz(_)
                    | Value::TimestamptzArray(_)
                    | Value::Composite(_)
                    | Value::RecordArray(_) => zoned_text(fv, zoned),
                    other => super::strings::value_to_format_text(other),
                };
                push_field(&mut out, &field);
            }
            out.push(')');
            out
        }
        other => super::value_to_text(other),
    }
}

/// A field of PostgreSQL's record text: double-quoted, `"` and `\` doubled,
/// when empty or holding a delimiter, a parenthesis or a space.
fn push_field(out: &mut String, field: &str) {
    let needs_quote = field.is_empty()
        || field
            .chars()
            .any(|c| matches!(c, ',' | '(' | ')' | '"' | '\\') || c.is_whitespace());
    if !needs_quote {
        out.push_str(field);
        return;
    }
    out.push('"');
    for c in field.chars() {
        match c {
            '"' => out.push_str("\"\""),
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
    }
    out.push('"');
}

/// The record's text in the session's zone.
pub(crate) fn session_text(v: &Value<'_>, ctx: &EvalContext<'_>) -> String {
    zoned_text(v, &|t| {
        let abbr = ctx.session_tz_abbrev_at(t);
        super::format::format_timestamptz_tz(
            t,
            &ctx.render_style,
            ctx.session_tz_offset_at(t),
            abbr.as_deref(),
        )
    })
}

/// A record's fields as JSON builders take them: a timestamptz field is
/// ISO 8601 in the session's zone. A field that does not carry its type
/// finds it in the row's schema by its name, when one column alone has it.
pub(super) fn json_fields(fields: &mut [(String, Value<'static>)], ctx: &EvalContext<'_>) {
    json_fields_at(fields, ctx, true);
}

/// [`json_fields`] of a record a JSON aggregate collected: its fields' own
/// types alone decide.
pub(crate) fn json_record(v: &mut Value<'static>, ctx: &EvalContext<'_>) {
    if let Value::Composite(fields) = v {
        json_fields_at(fields, ctx, false);
    }
}

fn json_fields_at(fields: &mut [(String, Value<'static>)], ctx: &EvalContext<'_>, top: bool) {
    for (fname, fv) in fields.iter_mut() {
        let t = match fv {
            Value::Timestamptz(t) => *t,
            Value::Composite(inner) => {
                json_fields_at(inner, ctx, false);
                continue;
            }
            Value::Timestamp(t) if top => {
                let mut named = ctx.columns.iter().filter(|c| &c.name == fname);
                match (named.next(), named.next()) {
                    (Some(c), None) if c.ty == DataType::Timestamptz => *t,
                    _ => continue,
                }
            }
            _ => continue,
        };
        let txt = super::json_timestamptz_text(t, ctx);
        *fv = Value::json(alloc::format!("\"{txt}\""));
    }
}
