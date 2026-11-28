//! The text input of ranges and multiranges as PostgreSQL 18.6 reads it,
//! refused with its errors: a multirange is `{` ranges or `empty` separated
//! by commas `}`, whitespace allowed between them, and a range inside it is
//! read as a range of its own is.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{RangeKind, RangeSpan, Value};

use crate::EngineError;
use crate::conversions::{RangeParseError, parse_range_str};
use crate::eval::EvalError;

fn refused(detail: String) -> EngineError {
    EngineError::Eval(EvalError::TypeMismatch { detail })
}

/// The range `s` writes, refused with PostgreSQL's error.
pub(crate) fn range(s: &str, kind: RangeKind) -> Result<Value<'static>, EngineError> {
    parse_range_str(s, kind).map_err(|e| match e {
        RangeParseError::Misordered => refused(String::from(
            "range lower bound must be less than or equal to range upper bound",
        )),
        RangeParseError::Malformed(why) => {
            let why = match why {
                "" => String::new(),
                why => alloc::format!("\nDETAIL:  {why}"),
            };
            refused(alloc::format!("malformed range literal: \"{s}\"{why}"))
        }
        RangeParseError::BadElement(bad) => refused(match kind {
            spg_storage::RangeKind::Sub(spg_storage::RangeSub::Enum, n) => alloc::format!(
                "invalid input value for enum {}: \"{bad}\"",
                crate::stmt_ranges::subtype_name(n).unwrap_or("?")
            ),
            _ => alloc::format!(
                "invalid input syntax for type {}: \"{bad}\"",
                crate::conversions::range_element_type_name(kind)
            ),
        }),
    })
}

/// The ranges `s` writes, each one's text (`empty` for an empty one); the
/// error is the DETAIL PostgreSQL gives for text that is no multirange.
fn pieces(s: &str) -> Result<Vec<&str>, &'static str> {
    let rest = ws(s);
    let Some(mut rest) = rest.strip_prefix('{') else {
        return Err("Missing left brace.");
    };
    let mut out = Vec::new();
    rest = ws(rest);
    if let Some(after) = rest.strip_prefix('}') {
        return closed(after, out);
    }
    loop {
        rest = ws(rest);
        let (piece, after) = if rest.len() >= 5 && rest[..5].eq_ignore_ascii_case("empty") {
            rest.split_at(5)
        } else if rest.starts_with(['[', '(']) {
            let end = range_end(rest).ok_or("Unexpected end of input.")?;
            rest.split_at(end)
        } else if rest.is_empty() {
            return Err("Unexpected end of input.");
        } else {
            return Err("Expected range start.");
        };
        out.push(piece);
        rest = ws(after);
        match rest.chars().next() {
            Some(',') => rest = &rest[1..],
            Some('}') => return closed(&rest[1..], out),
            None => return Err("Unexpected end of input."),
            Some(_) => return Err("Expected comma or end of multirange."),
        }
    }
}

fn ws(t: &str) -> &str {
    t.trim_start_matches(|c: char| c.is_ascii_whitespace())
}

fn closed<'a>(after: &str, out: Vec<&'a str>) -> Result<Vec<&'a str>, &'static str> {
    if ws(after).is_empty() {
        Ok(out)
    } else {
        Err("Junk after closing right brace.")
    }
}

/// Where the range at the start of `s` ends: after the first `]` or `)`
/// outside quotes.
fn range_end(s: &str) -> Option<usize> {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in s.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ']' | ')' if !quoted => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// The ranges of the multirange `s` writes, refused with PostgreSQL's error.
pub(crate) fn multirange(s: &str, kind: RangeKind) -> Result<Vec<RangeSpan>, EngineError> {
    let pieces = pieces(s).map_err(|why| {
        refused(alloc::format!(
            "malformed multirange literal: \"{s}\"\nDETAIL:  {why}"
        ))
    })?;
    let span = |piece: &str| match range(piece, kind)? {
        Value::Range {
            lower,
            upper,
            lower_inc,
            upper_inc,
            empty,
            ..
        } => Ok(RangeSpan {
            lower,
            upper,
            lower_inc,
            upper_inc,
            empty,
        }),
        _ => Err(refused(alloc::format!(
            "malformed range literal: \"{piece}\""
        ))),
    };
    pieces.into_iter().map(span).collect()
}
