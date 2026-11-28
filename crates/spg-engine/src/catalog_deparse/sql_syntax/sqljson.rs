//! The SQL/JSON query calls as PostgreSQL 18.6's deparse writes them back:
//! the path in its canonical jsonpath spelling, the PASSING values typed,
//! the RETURNING type always (text for JSON_VALUE, jsonb for JSON_QUERY),
//! JSON_QUERY's wrapper and quotes always, and a behavior only where it is
//! not the function's default (an empty array written `EMPTY ARRAY`).

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Expr, Literal};

use super::super::{Ctx, Parent, side};

fn word(e: &Expr) -> &str {
    match e {
        Expr::Literal(Literal::String(s)) => s,
        _ => "",
    }
}

/// `None` where `name` is not one of the SQL/JSON query calls.
pub(super) fn render_sqljson(name: &str, args: &[Expr], cx: &Ctx<'_>) -> Option<String> {
    let what = match name {
        "__json_exists" => "JSON_EXISTS",
        "__json_value" => "JSON_VALUE",
        "__json_query" => "JSON_QUERY",
        _ => return None,
    };
    let [
        item,
        path,
        returning,
        wrapper,
        quotes,
        ek,
        ed,
        rk,
        rd,
        passing @ ..,
    ] = args
    else {
        return None;
    };
    let typed = |e: &Expr| side(e, Some("text"), cx, Parent::Top);
    let path = match path {
        Expr::Literal(Literal::String(p)) => {
            let canonical = crate::json::jsonpath::canonical(p).unwrap_or_else(|_| p.clone());
            format!("'{}'", canonical.replace('\'', "''"))
        }
        other => side(other, Some("jsonpath"), cx, Parent::Top),
    };
    let mut out = format!("{what}({}, {path}", typed(item));
    for (i, pair) in passing.chunks(2).enumerate() {
        if let [n, v] = pair {
            let head = if i == 0 { " PASSING " } else { ", " };
            out.push_str(&format!(
                "{head}{} AS {}",
                typed(v),
                spg_sql::keywords::quote(word(n))
            ));
        }
    }
    let target = match returning {
        Expr::Cast { target, .. } => Some(crate::catalog_deparse::casts::canonical(target)),
        _ => None,
    };
    match (name, target) {
        ("__json_exists", _) => {}
        (_, Some(t)) => out.push_str(&format!(" RETURNING {t}")),
        ("__json_value", None) => out.push_str(" RETURNING text"),
        (_, None) => out.push_str(" RETURNING jsonb"),
    }
    if name == "__json_query" {
        out.push_str(match word(wrapper) {
            "conditional" => " WITH CONDITIONAL WRAPPER",
            "unconditional" => " WITH UNCONDITIONAL WRAPPER",
            _ => " WITHOUT WRAPPER",
        });
        out.push_str(if word(quotes) == "omit" {
            " OMIT QUOTES"
        } else {
            " KEEP QUOTES"
        });
    }
    let default = if name == "__json_exists" {
        "false"
    } else {
        "null"
    };
    for (k, d, on) in [(ek, ed, "EMPTY"), (rk, rd, "ERROR")] {
        match word(k) {
            "" => {}
            kw if kw == default => {}
            "default" => out.push_str(&format!(" DEFAULT {} ON {on}", typed(d))),
            kw => out.push_str(&format!(" {} ON {on}", kw.to_ascii_uppercase())),
        }
    }
    Some(out + ")")
}
