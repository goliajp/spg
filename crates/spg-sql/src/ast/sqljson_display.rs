//! The SQL/JSON query calls printed back in their own syntax, each clause
//! as written, so a statement's text reads to the same call.

use core::fmt;

use super::{Expr, Literal};

fn keyword(e: &Expr) -> &str {
    match e {
        Expr::Literal(Literal::String(s)) => s,
        _ => "",
    }
}

/// `None` where `name` is not one of the SQL/JSON query calls.
pub(super) fn write(f: &mut fmt::Formatter<'_>, name: &str, args: &[Expr]) -> Option<fmt::Result> {
    let what = match name {
        "__json_exists" => "JSON_EXISTS",
        "__json_value" => "JSON_VALUE",
        "__json_query" => "JSON_QUERY",
        _ => return None,
    };
    let [
        ctx,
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
    Some((|| {
        write!(f, "{what}({ctx}, {path}")?;
        for (i, pair) in passing.chunks(2).enumerate() {
            if let [n, v] = pair {
                let head = if i == 0 { " PASSING " } else { ", " };
                write!(f, "{head}{v} AS {}", super::quote_ident(keyword(n)))?;
            }
        }
        if let Expr::Cast { target, .. } = returning {
            write!(f, " RETURNING {target}")?;
        }
        match keyword(wrapper) {
            "without" => f.write_str(" WITHOUT WRAPPER")?,
            "conditional" => f.write_str(" WITH CONDITIONAL WRAPPER")?,
            "unconditional" => f.write_str(" WITH UNCONDITIONAL WRAPPER")?,
            _ => {}
        }
        match keyword(quotes) {
            "keep" => f.write_str(" KEEP QUOTES")?,
            "omit" => f.write_str(" OMIT QUOTES")?,
            _ => {}
        }
        for (k, d, on) in [(ek, ed, "EMPTY"), (rk, rd, "ERROR")] {
            match keyword(k) {
                "" => {}
                "default" => write!(f, " DEFAULT {d} ON {on}")?,
                kw => write!(f, " {} ON {on}", kw.to_ascii_uppercase())?,
            }
        }
        f.write_str(")")
    })())
}
