//! Effective PostgreSQL timestamp precision and its diagnostic.

use super::Parser;
use crate::ast::CastTarget;
use crate::lexer::Token;

const MAX_PRECISION: i32 = 6;
const WARNING_SUFFIX: &str = " precision reduced to maximum allowed, 6";

/// Whether a parser diagnostic is a timestamp precision warning.
#[must_use]
pub fn is_timestamp_precision_warning(message: &str) -> bool {
    message.starts_with("TIMESTAMP(") && message.ends_with(WARNING_SUFFIX)
}

pub(super) fn effective_timestamp_precision(precision: i32) -> i32 {
    precision.min(MAX_PRECISION)
}

impl Parser {
    pub(super) fn normalize_timestamp_cast(
        &mut self,
        target: CastTarget,
        spelling: Option<&str>,
        schema: Option<&str>,
    ) -> CastTarget {
        if self.mysql_dialect
            || self.older_release
            || !matches!(schema, None | Some("pg_catalog"))
            || !spelling.is_some_and(|name| {
                name.eq_ignore_ascii_case("timestamp") || name.eq_ignore_ascii_case("timestamptz")
            })
        {
            return target;
        }
        let CastTarget::Named(name) = &target else {
            return target;
        };
        let Some((base, precision)) = name.split_once('(') else {
            return target;
        };
        let Some(precision) = precision
            .strip_suffix(')')
            .and_then(|n| n.parse::<i32>().ok())
        else {
            return target;
        };
        let effective = self.limit_timestamp_precision(precision, base == "timestamptz");
        if effective == precision {
            target
        } else {
            CastTarget::Named(alloc::format!("{base}({effective})"))
        }
    }

    fn limit_timestamp_precision(&mut self, precision: i32, with_time_zone: bool) -> i32 {
        if precision > MAX_PRECISION {
            let zone = if with_time_zone {
                " WITH TIME ZONE"
            } else {
                ""
            };
            self.notices.push(alloc::format!(
                "TIMESTAMP({precision}){zone}{WARNING_SUFFIX}"
            ));
        }
        effective_timestamp_precision(precision)
    }

    /// `WITH TIME ZONE` (true) or `WITHOUT TIME ZONE` (false) after a
    /// time or timestamp type name, consumed when present.
    pub(super) fn take_zone_suffix(&mut self) -> Option<bool> {
        let word = |t: Option<&Token>, w: &str| matches!(t, Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w));
        let at = |i: usize| self.tokens.get(self.pos + i);
        let with = word(at(0), "with");
        if !(with || word(at(0), "without")) || !word(at(1), "time") || !word(at(2), "zone") {
            return None;
        }
        self.pos += 3;
        Some(with)
    }
}
