//! What the RETURNING type is, as the reading of a result needs it.

use spg_sql::ast::CastTarget;

pub(super) fn is_json(t: &CastTarget) -> bool {
    match t {
        CastTarget::Json | CastTarget::Jsonb => true,
        CastTarget::Named(n) => n.eq_ignore_ascii_case("json") || n.eq_ignore_ascii_case("jsonb"),
        _ => false,
    }
}

/// A character type's declared length and the name an error gives the type.
pub(super) fn char_limit(t: &CastTarget) -> Option<(usize, &'static str)> {
    let CastTarget::Named(n) = t else { return None };
    let (base, rest) = n.split_once('(')?;
    let len = rest.trim_end_matches(')').trim().parse().ok()?;
    let shown = match base.trim().to_ascii_lowercase().as_str() {
        "varchar" | "character varying" => "character varying",
        "char" | "character" | "bpchar" => "character",
        _ => return None,
    };
    Some((len, shown))
}

pub(super) fn is_array(t: &CastTarget) -> bool {
    match t {
        CastTarget::TextArray | CastTarget::IntArray | CastTarget::BigIntArray => true,
        CastTarget::Named(n) => n.ends_with("[]"),
        _ => false,
    }
}
