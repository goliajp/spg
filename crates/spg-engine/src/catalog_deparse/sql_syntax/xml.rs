//! The SQL/XML calls as PostgreSQL 18.6's deparse writes them back:
//! `XMLELEMENT(NAME foo, XMLATTRIBUTES(a AS b), 'c')`, `XMLFOREST(a AS a)`,
//! `XMLPARSE(CONTENT a STRIP WHITESPACE)`, `XMLSERIALIZE(CONTENT x AS text
//! NO INDENT)` (a typmod'd type cast again outside), `XMLPI(NAME php, a)`,
//! `XMLROOT(x, VERSION '1.0'::text, STANDALONE YES)`, `XMLCONCAT(x, y)`,
//! `x IS DOCUMENT` and `XMLEXISTS(('/r'::text) PASSING (x))`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};

use super::super::{Ctx, Parent, render, side};

fn word(e: &Expr) -> String {
    match e {
        Expr::Literal(Literal::String(s)) => s.to_ascii_uppercase(),
        _ => String::new(),
    }
}

fn xml_name(e: &Expr) -> String {
    match e {
        Expr::Literal(Literal::String(s)) => spg_sql::keywords::quote(s),
        _ => String::new(),
    }
}

/// `v AS name, …` from the `name, v` pairs the parser lowered them to.
fn named(pairs: &[Expr], cx: &Ctx<'_>) -> String {
    let each = pairs.chunks(2).filter_map(|p| match p {
        [n, v] => Some(format!(
            "{} AS {}",
            side(v, None, cx, Parent::Top),
            xml_name(n)
        )),
        _ => None,
    });
    each.collect::<Vec<_>>().join(", ")
}

/// `None` where `name` is not one of the SQL/XML calls.
pub(super) fn render_xml(name: &str, args: &[Expr], cx: &Ctx<'_>) -> Option<String> {
    let plain = |e: &Expr| side(e, None, cx, Parent::Top);
    Some(match (name, args) {
        ("__xmlparse", [src, mode, ws]) => {
            format!(
                "XMLPARSE({} {} {} WHITESPACE)",
                word(mode),
                // the text it parses, typed as its parameter
                side(src, Some("text"), cx, Parent::Top),
                word(ws)
            )
        }
        ("xmlelement", [n, Expr::Literal(Literal::Integer(k)), rest @ ..]) => {
            let at = usize::try_from(*k)
                .unwrap_or(0)
                .saturating_mul(2)
                .min(rest.len());
            let (attrs, content) = rest.split_at(at);
            let mut out = format!("XMLELEMENT(NAME {}", xml_name(n));
            if !attrs.is_empty() {
                out.push_str(&format!(", XMLATTRIBUTES({})", named(attrs, cx)));
            }
            for c in content {
                out.push_str(&format!(", {}", plain(c)));
            }
            out + ")"
        }
        ("xmlforest", pairs) => format!("XMLFOREST({})", named(pairs, cx)),
        ("xmlconcat", items) => {
            let items: Vec<String> = items.iter().map(plain).collect();
            format!("XMLCONCAT({})", items.join(", "))
        }
        ("__xmlserialize", [src, mode, ty @ Expr::Cast { .. }, indent]) => {
            // the type as a cast names it: `NULL::character varying(10)`
            let cast = render(ty, cx);
            let ty = cast
                .strip_prefix("NULL::")
                .or_else(|| cast.strip_prefix("(NULL)::"))
                .unwrap_or(&cast);
            let call = format!(
                "XMLSERIALIZE({} {} AS {ty} {})",
                word(mode),
                plain(src),
                word(indent)
            );
            if ty.contains('(') {
                format!("({call})::{ty}")
            } else {
                call
            }
        }
        ("__xmlpi", [n]) => format!("XMLPI(NAME {})", xml_name(n)),
        ("__xmlpi", [n, v]) => format!("XMLPI(NAME {}, {})", xml_name(n), plain(v)),
        ("__xmlroot", [src, standalone, version @ ..]) => {
            let version = match version {
                [v] => side(v, Some("text"), cx, Parent::Top),
                _ => String::from("NO VALUE"),
            };
            let mut out = format!("XMLROOT({}, VERSION {version}", plain(src));
            if word(standalone) != "OMITTED" {
                out.push_str(&format!(", STANDALONE {}", word(standalone)));
            }
            out + ")"
        }
        ("xmlexists", [path, src]) => format!(
            "XMLEXISTS(({}) PASSING ({}))",
            side(path, Some("text"), cx, Parent::Top),
            plain(src)
        ),
        ("__xml_is_document", [x]) => format!("{} IS DOCUMENT", plain(x)),
        _ => return None,
    })
}
