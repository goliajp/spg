//! The SQL/XML calls printed back in their own syntax, so that a view's
//! stored text reads to the same calls: XMLPARSE, XMLELEMENT with its
//! XMLATTRIBUTES, XMLFOREST, XMLSERIALIZE, XMLPI, XMLROOT, XMLEXISTS and
//! `x IS DOCUMENT`. A keyword the syntax takes is carried as a string.

use alloc::string::String;
use core::fmt;

use super::{Expr, Literal};

fn text(e: &Expr) -> &str {
    match e {
        Expr::Literal(Literal::String(s)) => s,
        _ => "",
    }
}

fn keyword(e: &Expr) -> String {
    text(e).to_ascii_uppercase()
}

fn xml_name(e: &Expr) -> String {
    super::quote_ident(text(e))
}

/// `v AS name, …` from the `name, v` pairs the parser lowered them to.
fn named(f: &mut fmt::Formatter<'_>, pairs: &[Expr]) -> fmt::Result {
    for (i, pair) in pairs.chunks(2).enumerate() {
        if let [n, v] = pair {
            let sep = if i == 0 { "" } else { ", " };
            write!(f, "{sep}{v} AS {}", xml_name(n))?;
        }
    }
    Ok(())
}

/// `None` where `name` is not one of the SQL/XML calls.
pub(super) fn write(f: &mut fmt::Formatter<'_>, name: &str, args: &[Expr]) -> Option<fmt::Result> {
    Some(match (name, args) {
        ("__xmlparse", [src, mode, ws]) => write!(
            f,
            "XMLPARSE({} {src} {} WHITESPACE)",
            keyword(mode),
            keyword(ws)
        ),
        ("xmlelement", [n, Expr::Literal(Literal::Integer(k)), rest @ ..]) => {
            let at = usize::try_from(*k)
                .unwrap_or(0)
                .saturating_mul(2)
                .min(rest.len());
            let (attrs, content) = rest.split_at(at);
            (|| {
                write!(f, "XMLELEMENT(NAME {}", xml_name(n))?;
                if !attrs.is_empty() {
                    f.write_str(", XMLATTRIBUTES(")?;
                    named(f, attrs)?;
                    f.write_str(")")?;
                }
                for c in content {
                    write!(f, ", {c}")?;
                }
                f.write_str(")")
            })()
        }
        ("xmlforest", pairs) => (|| {
            f.write_str("XMLFOREST(")?;
            named(f, pairs)?;
            f.write_str(")")
        })(),
        ("__xmlserialize", [src, mode, Expr::Cast { target, .. }, indent]) => write!(
            f,
            "XMLSERIALIZE({} {src} AS {target} {})",
            keyword(mode),
            keyword(indent)
        ),
        ("__xmlpi", [n]) => write!(f, "XMLPI(NAME {})", xml_name(n)),
        ("__xmlpi", [n, v]) => write!(f, "XMLPI(NAME {}, {v})", xml_name(n)),
        ("__xmlroot", [src, standalone, version @ ..]) => (|| {
            write!(f, "XMLROOT({src}, VERSION ")?;
            match version {
                [v] => write!(f, "{v}")?,
                _ => f.write_str("NO VALUE")?,
            }
            if text(standalone) != "omitted" {
                write!(f, ", STANDALONE {}", keyword(standalone))?;
            }
            f.write_str(")")
        })(),
        ("xmlconcat", items) => (|| {
            f.write_str("XMLCONCAT(")?;
            for (i, x) in items.iter().enumerate() {
                write!(f, "{}{x}", if i == 0 { "" } else { ", " })?;
            }
            f.write_str(")")
        })(),
        ("xmlexists", [path, src]) => write!(f, "XMLEXISTS({path} PASSING {src})"),
        ("__xml_is_document", [x]) => write!(f, "({x} IS DOCUMENT)"),
        _ => return None,
    })
}
