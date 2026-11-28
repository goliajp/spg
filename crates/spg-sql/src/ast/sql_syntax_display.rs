//! A call written in SQL's own syntax, printed back in it so that it reads
//! to the same call: `x AT TIME ZONE z`, `POSITION(s IN t)`, `TRIM(…)`,
//! `SUBSTRING(…)`, `OVERLAY(…)`, `x IS NORMALIZED` and the SQL value
//! functions (`CURRENT_TIME(2)`).

use core::fmt;

use super::{Expr, Literal};

/// The form keyword of `IS NFC NORMALIZED`, carried as a string argument.
fn normal_form(e: Option<&Expr>) -> Option<&str> {
    match e {
        Some(Expr::Literal(Literal::String(s))) => Some(s),
        _ => None,
    }
}

pub(super) fn write(f: &mut fmt::Formatter<'_>, name: &str, args: &[Expr]) -> fmt::Result {
    if let Some(done) = super::xml_display::write(f, name, args) {
        return done;
    }
    if let Some(done) = super::sqljson_display::write(f, name, args) {
        return done;
    }
    match (name, args) {
        (crate::parser::CURRENT_OF, [Expr::Literal(Literal::String(cursor))]) => {
            write!(f, "CURRENT OF {}", super::quote_ident(cursor))
        }
        ("timezone", [z, x]) => write!(f, "({x} AT TIME ZONE {z})"),
        ("position", [t, s]) => write!(f, "POSITION(({s}) IN ({t}))"),
        ("pg_collation_for", [x]) => write!(f, "COLLATION FOR ({x})"),
        ("substring" | "substr", [t, from]) => {
            write!(f, "{}({t} FROM {from})", name.to_ascii_uppercase())
        }
        ("substring" | "substr", [t, from, len]) => {
            write!(
                f,
                "{}({t} FROM {from} FOR {len})",
                name.to_ascii_uppercase()
            )
        }
        ("__substring_similar", [t, p, e]) => write!(f, "SUBSTRING({t} SIMILAR {p} ESCAPE {e})"),
        ("btrim" | "ltrim" | "rtrim", [t, chars @ ..]) => {
            let mode = trim_mode(name);
            match chars {
                [c] => write!(f, "TRIM({mode} {c} FROM {t})"),
                _ => write!(f, "TRIM({mode} FROM {t})"),
            }
        }
        ("overlay", [t, r, from]) => write!(f, "OVERLAY({t} PLACING {r} FROM {from})"),
        ("overlay", [t, r, from, len]) => {
            write!(f, "OVERLAY({t} PLACING {r} FROM {from} FOR {len})")
        }
        ("is_normalized", [x, rest @ ..]) => match normal_form(rest.first()) {
            Some(form) => write!(f, "({x} IS {form} NORMALIZED)"),
            None => write!(f, "({x} IS NORMALIZED)"),
        },
        // a SQL value function is a keyword, `CURRENT_TIME(2)` with a precision
        (_, [p, ..]) => write!(f, "{}({p})", name.to_ascii_uppercase()),
        (_, []) => f.write_str(&name.to_ascii_uppercase()),
    }
}

/// TRIM's keyword for the built-in it calls.
fn trim_mode(name: &str) -> &'static str {
    match name {
        "ltrim" => "LEADING",
        "rtrim" => "TRAILING",
        _ => "BOTH",
    }
}
