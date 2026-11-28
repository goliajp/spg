//! A call written in SQL's own syntax as PostgreSQL 18.6's deparse writes
//! it back: `(x AT TIME ZONE 'z'::text)`, `POSITION(('b'::text) IN (a))`,
//! `TRIM(BOTH 'x'::text FROM a)`, `SUBSTRING(a FROM 2 FOR 1)`,
//! `OVERLAY(a PLACING 'z'::text FROM 2)`, `(a IS NFC NORMALIZED)`,
//! `NORMALIZE(a, NFKC)`, and the SQL value functions as keywords. A string
//! argument is typed as the string it works on.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CallSyntax, Expr, Literal};

use super::{Ctx, Parent, literal_type, render, side};

mod sqljson;
mod xml;

/// The form keyword `NFC`, `NFKD`, … that the parser carries as a string.
fn form(e: Option<&Expr>) -> Option<&str> {
    match e {
        Some(Expr::Literal(Literal::String(f))) => Some(f),
        _ => None,
    }
}

/// `None` where the call is written as an ordinary one: a SUBSTRING whose
/// FROM is a pattern calls the regular-expression form, which PostgreSQL
/// writes as `"substring"(a, 'x.'::text)`.
pub(super) fn render_sql(
    syntax: CallSyntax,
    name: &str,
    args: &[Expr],
    cx: &Ctx<'_>,
) -> Option<String> {
    if name == "normalize" {
        let [x, rest @ ..] = args else { return None };
        return Some(match form(rest.first()) {
            Some(f) => format!("NORMALIZE({}, {f})", render(x, cx)),
            None => format!("NORMALIZE({})", render(x, cx)),
        });
    }
    if syntax != CallSyntax::Sql {
        return None;
    }
    if let Some(xml) = xml::render_xml(name, args, cx) {
        return Some(xml);
    }
    if let Some(json) = sqljson::render_sqljson(name, args, cx) {
        return Some(json);
    }
    // the type of the string the call works on, which its other strings take
    let of = |e: &Expr| literal_type(e, cx).unwrap_or_else(|| String::from("text"));
    let arg = |e: &Expr, ty: &str| side(e, Some(ty), cx, Parent::Top);
    Some(match (name, args) {
        ("timezone", [z, x]) => format!(
            "({} AT TIME ZONE {})",
            side(x, None, cx, Parent::Compare),
            arg(z, "text")
        ),
        ("pg_collation_for", [x]) => format!("COLLATION FOR ({})", render(x, cx)),
        ("position", [t, s]) => {
            let ty = literal_type(t, cx).unwrap_or_else(|| of(s));
            format!("POSITION(({}) IN ({}))", arg(s, &ty), arg(t, &ty))
        }
        ("substring" | "substr", [_, Expr::Literal(Literal::String(_)), ..]) => return None,
        ("substring" | "substr", [t, from, len @ ..]) => {
            let ty = of(t);
            let mut out = format!("SUBSTRING({} FROM {}", arg(t, &ty), render(from, cx));
            if let [len] = len {
                out.push_str(&format!(" FOR {}", render(len, cx)));
            }
            out + ")"
        }
        ("__substring_similar", [t, p, e]) => {
            let ty = of(t);
            format!(
                "SUBSTRING({} SIMILAR {} ESCAPE {})",
                arg(t, &ty),
                arg(p, &ty),
                arg(e, &ty)
            )
        }
        ("btrim" | "ltrim" | "rtrim", [t, chars @ ..]) => {
            let mode = match name {
                "ltrim" => "LEADING",
                "rtrim" => "TRAILING",
                _ => "BOTH",
            };
            let ty = of(t);
            match chars {
                [c] => format!("TRIM({mode} {} FROM {})", arg(c, &ty), arg(t, &ty)),
                _ => format!("TRIM({mode} FROM {})", arg(t, &ty)),
            }
        }
        ("overlay", [t, r, from, len @ ..]) => {
            let ty = of(t);
            let mut out = format!(
                "OVERLAY({} PLACING {} FROM {}",
                arg(t, &ty),
                arg(r, &ty),
                render(from, cx)
            );
            if let [len] = len {
                out.push_str(&format!(" FOR {}", render(len, cx)));
            }
            out + ")"
        }
        ("is_normalized", [x, rest @ ..]) => match form(rest.first()) {
            Some(f) => format!("({} IS {f} NORMALIZED)", arg(x, "text")),
            None => format!("({} IS NORMALIZED)", arg(x, "text")),
        },
        // a SQL value function is a keyword, `CURRENT_TIME(2)` with a precision
        (_, [p, ..]) => format!("{}({})", name.to_ascii_uppercase(), render(p, cx)),
        (_, []) => name.to_ascii_uppercase(),
    })
}
