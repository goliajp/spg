//! `COMMENT ON`, written back.

use alloc::string::String;
use core::fmt;

/// `kind` is the parser's lowercase word (`materialized` for a
/// materialized view); `name` may be a key, whose schema separator is
/// written as the dot it was.
pub(super) fn write(
    f: &mut fmt::Formatter<'_>,
    kind: &str,
    name: &str,
    args: Option<&[String]>,
    comment: Option<&str>,
) -> fmt::Result {
    let kind = if kind == "materialized" {
        String::from("MATERIALIZED VIEW")
    } else {
        kind.to_uppercase()
    };
    let name = name.replace(crate::namespace::SEP, ".");
    write!(f, "COMMENT ON {kind} {name}")?;
    if let Some(args) = args {
        write!(f, "({})", args.join(", "))?;
    }
    match comment {
        Some(c) => write!(f, " IS '{}'", c.replace('\'', "''")),
        None => f.write_str(" IS NULL"),
    }
}
