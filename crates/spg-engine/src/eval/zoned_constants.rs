//! A timestamptz constant in a stored definition names an instant; the
//! catalog's deparse functions show it in the reading session's zone, as
//! PostgreSQL does (`'2020-01-01 00:00:00+09'` under Asia/Tokyo,
//! `'2019-12-31 15:00:00+00'` under UTC).

use alloc::string::String;

use spg_storage::Value;

use super::EvalContext;
use super::functions::ids;

const ZONED: &str = "::timestamp with time zone";

/// `v` with its timestamptz constants shown in the session zone, when `id`
/// is one of the functions that return a definition's text, and with the
/// collation names an older release stored respelled as pg_collation rows.
pub(super) fn shown(id: u16, v: Value<'static>, ctx: &EvalContext<'_>) -> Value<'static> {
    let v = respelled(id, v, ctx);
    if !matches!(
        id,
        ids::pg_get_constraintdef | ids::pg_get_viewdef | ids::pg_get_expr
    ) {
        return v;
    }
    match &v {
        Value::Text(s) if s.contains(ZONED) => Value::text(in_zone(s, ctx)),
        _ => v,
    }
}

/// A definition pg_dump reads (an index's, a constraint's, a trigger's, a
/// view's or a materialized view's, or a stored expression's) with each
/// collation name a release before 9.2.0 resolved under a spelling
/// pg_collation does not list written as the row it performs; text this
/// release stored passed exact resolution and is unchanged.
fn respelled(id: u16, v: Value<'static>, ctx: &EvalContext<'_>) -> Value<'static> {
    let definition = matches!(
        id,
        ids::pg_get_constraintdef
            | ids::pg_get_viewdef
            | ids::pg_get_expr
            | ids::pg_get_indexdef
            | ids::pg_get_triggerdef
    );
    let changed = match (&v, ctx.catalog) {
        (Value::Text(s), Some(cat)) if definition => {
            match crate::ddl::older_spelling::stored_text(cat, s) {
                alloc::borrow::Cow::Owned(s) => Some(s),
                alloc::borrow::Cow::Borrowed(_) => None,
            }
        }
        _ => None,
    };
    changed.map_or(v, Value::text)
}

fn in_zone(sql: &str, ctx: &EvalContext<'_>) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(open) = rest.find('\'') {
        out.push_str(&rest[..open]);
        let body = &rest[open + 1..];
        // a doubled quote is one quote inside the literal
        let mut close = 0;
        while let Some(at) = body[close..].find('\'') {
            close += at;
            if body[close + 1..].starts_with('\'') {
                close += 2;
            } else {
                break;
            }
        }
        let literal = &body[..close];
        let after = &body[(close + 1).min(body.len())..];
        match super::parse_timestamp_literal_tz_ordered_pub(literal, super::DateOrder::Mdy) {
            Some((utc, true)) if after.starts_with(ZONED) => {
                let local = super::format_timestamptz_at(utc, ctx.session_tz_offset_at(utc));
                out.push('\'');
                out.push_str(&local);
                out.push('\'');
            }
            _ => out.push_str(&rest[open..(open + 2 + close).min(rest.len())]),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}
