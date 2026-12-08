//! Effective PostgreSQL timestamp precision and its diagnostic.

use alloc::string::String;

use super::Parser;
use crate::ast::{
    AlterTableTarget, CastTarget, ColumnDef, CreateSchemaElement, PrecisionWarning, Statement,
};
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
            self.notices
                .push(warning_text(i64::from(precision), with_time_zone));
        }
        effective_timestamp_precision(precision)
    }

    /// The `( n )` after a PG timestamp column type, consumed: the precision the column keeps.
    /// A written precision above 6 is noted in `timestamp_over` for the column's warning.
    pub(super) fn take_timestamp_typmod(&mut self, schema: Option<&str>) -> Option<u8> {
        let written = match self.tokens.get(self.pos..self.pos + 3) {
            Some([Token::LParen, Token::Integer(n), Token::RParen]) => Some(*n),
            _ => None,
        };
        let over = written.filter(|&n| {
            n > i64::from(MAX_PRECISION)
                && !self.older_release
                && matches!(schema, None | Some("pg_catalog"))
        });
        let Some(n) = over else {
            return self.take_optional_paren_size();
        };
        self.pos += 3;
        self.timestamp_over = Some((n, false));
        Some(6)
    }

    /// The warning for the column whose type was just read, if its precision was over 6;
    /// `type_at` is the token its type name starts at.
    pub(super) fn take_precision_warning(&mut self, type_at: usize) -> Option<PrecisionWarning> {
        let (precision, zone) = self.timestamp_over.take()?;
        self.precision_warned = true;
        Some(PrecisionWarning {
            message: warning_text(precision, zone),
            token: type_at,
            position: None,
        })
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

fn warning_text(precision: i64, with_time_zone: bool) -> String {
    let zone = if with_time_zone {
        " WITH TIME ZONE"
    } else {
        ""
    };
    alloc::format!("TIMESTAMP({precision}){zone}{WARNING_SUFFIX}")
}

/// Gives each column warning in `stmt` the character position of its type name in `input`,
/// whose tokens start at the byte `offsets`.
pub(super) fn place_precision_warnings(stmt: &mut Statement, input: &str, offsets: &[usize]) {
    let place = |columns: &mut [ColumnDef]| {
        for w in columns
            .iter_mut()
            .filter_map(|c| c.precision_warning.as_mut())
        {
            w.position = offsets
                .get(w.token)
                .and_then(|&at| input.get(..at))
                .map(|before| before.chars().count() + 1);
        }
    };
    match stmt {
        Statement::CreateTable(t) => place(&mut t.columns),
        Statement::AlterTable(a) => {
            for target in &mut a.targets {
                if let AlterTableTarget::AddColumn { column, .. } = target {
                    place(core::slice::from_mut(column));
                }
            }
        }
        Statement::CreateSchema(s) => {
            for element in &mut s.elements {
                if let CreateSchemaElement::Table(t) = element {
                    place(&mut t.columns);
                }
            }
        }
        _ => {}
    }
}
