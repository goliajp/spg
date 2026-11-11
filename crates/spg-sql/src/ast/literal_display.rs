//! A literal printed back as SQL that reads to the same value.

use alloc::format;
use alloc::string::String;
use core::fmt;

use super::{Literal, render_exact_decimal, write_quoted};

/// An interval's three fields as PostgreSQL 18.6 prints them (`1 year 2
/// mons`, `-1 days +02:00:00`, `00:00:01.5`), which the interval reader
/// takes back.
pub(super) fn interval_text(months: i32, days: i32, micros: i64) -> String {
    let mut out = String::new();
    // a positive field after a negative one carries its sign
    let mut after_negative = false;
    let fields = [
        (i64::from(months / 12), "year"),
        (i64::from(months % 12), "mon"),
        (i64::from(days), "day"),
    ];
    for (n, unit) in fields.into_iter().filter(|(n, _)| *n != 0) {
        let sep = if out.is_empty() { "" } else { " " };
        let plus = if after_negative && n > 0 { "+" } else { "" };
        let s = if n == 1 { "" } else { "s" };
        out.push_str(&format!("{sep}{plus}{n} {unit}{s}"));
        after_negative = n < 0;
    }
    if micros != 0 || out.is_empty() {
        let sep = if out.is_empty() { "" } else { " " };
        let sign = match micros {
            m if m < 0 => "-",
            _ if after_negative => "+",
            _ => "",
        };
        let (all, frac) = (
            micros.unsigned_abs() / 1_000_000,
            micros.unsigned_abs() % 1_000_000,
        );
        out.push_str(&format!(
            "{sep}{sign}{:02}:{:02}:{:02}",
            all / 3600,
            all / 60 % 60,
            all % 60
        ));
        if frac != 0 {
            out.push_str(format!(".{frac:06}").trim_end_matches('0'));
        }
    }
    out
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(n) => write!(f, "{n}"),
            Self::Float(x) => {
                let s = format!("{x}");
                // Default Display for an integral f64 (e.g. 1.0) emits "1",
                // which would round-trip back to Integer. Force a dot.
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    f.write_str(&s)
                } else {
                    write!(f, "{s}.0")
                }
            }
            // the exact decimal `unscaled / 10^scale`, trailing zeros kept; a
            // whole one that would read back as an integer (`5.`, `1e1`)
            // keeps its point, so it stays numeric
            Self::Numeric { unscaled, scale } => {
                f.write_str(&render_exact_decimal(*unscaled, *scale))?;
                if *scale == 0 && i64::try_from(*unscaled).is_ok() {
                    f.write_str(".")?;
                }
                Ok(())
            }
            Self::NumericBig(s) => f.write_str(s),
            // Printed exactly as the text form was, so a reader cannot
            // tell whether the constant was decoded or not.
            Self::Timestamp { text, .. } | Self::Date { text, .. } => write_quoted(f, text),
            Self::TimestampTz { text, .. } => {
                write_quoted(f, text)?;
                f.write_str("::timestamptz")
            }
            Self::String(s) => write_quoted(f, s),
            Self::Bool(b) => f.write_str(if *b { "TRUE" } else { "FALSE" }),
            Self::Null => f.write_str("NULL"),
            // PG external array form. Display round-trip re-enters
            // through the column-typed text coerce, same as pgwire.
            Self::TextArray(items) => {
                f.write_str("'{")?;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    match it {
                        None => f.write_str("NULL")?,
                        Some(s) => {
                            f.write_str("\"")?;
                            for c in s.chars() {
                                match c {
                                    // array-element escapes
                                    '"' | '\\' => write!(f, "\\{c}")?,
                                    // the OUTER wrapper is a SQL string
                                    // literal — embedded quotes must
                                    // double, or the rendered form
                                    // (WAL replay parses it back) is
                                    // invalid SQL
                                    '\'' => f.write_str("''")?,
                                    _ => write!(f, "{c}")?,
                                }
                            }
                            f.write_str("\"")?;
                        }
                    }
                }
                f.write_str("}'")
            }
            Self::IntArray(items) => {
                f.write_str("'{")?;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    match it {
                        None => f.write_str("NULL")?,
                        Some(n) => write!(f, "{n}")?,
                    }
                }
                f.write_str("}'")
            }
            Self::BigIntArray(items) => {
                f.write_str("'{")?;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    match it {
                        None => f.write_str("NULL")?,
                        Some(n) => write!(f, "{n}")?,
                    }
                }
                f.write_str("}'")
            }
            Self::Vector(v) => {
                f.write_str("[")?;
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    // a dot or an exponent keeps the re-parse numeric, as Float's
                    let s = format!("{x}");
                    f.write_str(&s)?;
                    if !s.contains(['.', 'e', 'E']) {
                        f.write_str(".0")?;
                    }
                }
                f.write_str("]")
            }
            // the text as written, unless it reads otherwise on its own:
            // `INTERVAL '1' DAY` keeps only `'1'`, which is a second
            Self::Interval {
                months,
                days,
                micros,
                text,
            } => {
                let spelled = interval_text(*months, *days, *micros);
                let same =
                    crate::parser::parse_interval_text(text) == Some((*months, *days, *micros));
                let text = if same {
                    text.as_str()
                } else {
                    spelled.as_str()
                };
                f.write_str("INTERVAL '")?;
                for c in text.chars() {
                    if c == '\'' {
                        f.write_str("''")?;
                    } else {
                        write!(f, "{c}")?;
                    }
                }
                f.write_str("'")
            }
        }
    }
}
