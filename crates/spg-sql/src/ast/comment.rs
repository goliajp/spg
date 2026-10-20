//! `COMMENT ON`, written back.

use alloc::string::String;
use core::fmt;

/// `kind` is the parser's lowercase word (`materialized` for a
/// materialized view); `name` may be a key, whose schema separator is
/// written as the dot it was. A constraint's or trigger's own name is in
/// `args`, and `name` is what it is on.
pub(super) fn write(
    f: &mut fmt::Formatter<'_>,
    kind: &str,
    name: &str,
    args: Option<&[String]>,
    comment: Option<&str>,
) -> fmt::Result {
    let name: alloc::vec::Vec<String> = name
        .split([crate::namespace::SEP, '.'])
        .map(super::quote_ident)
        .collect();
    let name = name.join(".");
    match (kind, args) {
        ("constraint" | "trigger", Some([member])) => {
            let member = super::quote_ident(member);
            write!(f, "COMMENT ON {} {member} ON {name}", kind.to_uppercase())?;
        }
        ("domain constraint", Some([member])) => {
            let member = super::quote_ident(member);
            write!(f, "COMMENT ON CONSTRAINT {member} ON DOMAIN {name}")?;
        }
        _ => {
            let kind = if kind == "materialized" {
                String::from("MATERIALIZED VIEW")
            } else {
                kind.to_uppercase()
            };
            write!(f, "COMMENT ON {kind} {name}")?;
            if let Some(args) = args {
                write!(f, "({})", args.join(", "))?;
            }
        }
    }
    match comment {
        Some(c) => write!(f, " IS '{}'", c.replace('\'', "''")),
        None => f.write_str(" IS NULL"),
    }
}
