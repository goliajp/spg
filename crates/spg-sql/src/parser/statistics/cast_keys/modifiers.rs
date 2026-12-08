//! Validate the written syntax before using the normalized cast target.

use alloc::format;
use alloc::string::String;

use crate::lexer::Token::{self, As, Comma, DoubleColon, Ident, Integer, LParen, Minus, RParen};
use crate::parser::timestamp_precision::effective_timestamp_precision;

pub(super) fn spelling(
    written: &[Token],
    target: &str,
    qualified: bool,
) -> Option<(String, Option<String>)> {
    let [Ident(name), tail @ ..] = written else {
        return None;
    };
    let (display, tail) = match (name.as_str(), tail) {
        ("varchar" | "numeric" | "timestamp" | "timestamptz", _) => (name.as_str(), tail),
        ("decimal", _) if !qualified => (name.as_str(), tail),
        ("character", [Ident(varying), tail @ ..]) if !qualified && varying == "varying" => {
            ("character varying", tail)
        }
        _ => return None,
    };
    let (args, suffix) = arguments(display, tail, qualified)?;
    // the general cast parser can discard modifier tokens
    let canonical = match (display, suffix) {
        ("character varying", _) => "varchar",
        ("timestamp", " with time zone") => "timestamptz",
        _ => display,
    };
    if target != format!("{canonical}{args}") && !is_limited_timestamp(canonical, tail, target) {
        return None;
    }
    let prefix = if qualified { "pg_catalog." } else { "" };
    let unqualified = !qualified && display == "timestamptz";
    Some((
        format!("{prefix}{display}{args}{suffix}"),
        unqualified.then(|| name.clone()),
    ))
}

fn is_limited_timestamp(base: &str, tokens: &[Token], target: &str) -> bool {
    let [LParen, Integer(written), RParen, ..] = tokens else {
        return false;
    };
    if !matches!(base, "timestamp" | "timestamptz") {
        return false;
    }
    let Ok(written) = i32::try_from(*written) else {
        return false;
    };
    let effective = effective_timestamp_precision(written);
    effective != written && target == format!("{base}({effective})")
}

fn arguments(name: &str, tail: &[Token], qualified: bool) -> Option<(String, &'static str)> {
    let (args, rest) = match tail {
        tail if matches!(name, "timestamp" | "timestamptz")
            && !matches!(tail.first(), Some(LParen)) =>
        {
            (String::new(), tail)
        }
        [LParen, Integer(n), RParen, rest @ ..] if *n >= 0 => (format!("({n})"), rest),
        [LParen, Integer(n), Comma, Integer(scale), RParen, rest @ ..]
            if matches!(name, "numeric" | "decimal") && *n > 0 && *scale >= 0 =>
        {
            (format!("({n},{scale})"), rest)
        }
        [
            LParen,
            Integer(n),
            Comma,
            Minus,
            Integer(scale),
            RParen,
            rest @ ..,
        ] if matches!(name, "numeric" | "decimal") && *n > 0 && *scale > 0 => {
            (format!("({n},-{scale})"), rest)
        }
        _ => return None,
    };
    let suffix = match rest {
        [RParen | As | DoubleColon, ..] => "",
        [
            Ident(direction),
            Ident(time),
            Ident(zone),
            RParen | As | DoubleColon,
            ..,
        ] if name == "timestamp" && !qualified && time == "time" && zone == "zone" => {
            match direction.as_str() {
                "with" => " with time zone",
                "without" => " without time zone",
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((args, suffix))
}
