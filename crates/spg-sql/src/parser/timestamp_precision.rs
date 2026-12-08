//! Effective PostgreSQL time, timestamp and interval precision and its diagnostic.

use alloc::string::String;

use super::Parser;
use crate::ast::{
    AlterTableTarget, CastTarget, ColumnDef, CreateSchemaElement, PrecisionWarning, Statement,
};
use crate::lexer::Token;

const MAX_PRECISION: i32 = 6;
const WARNING_SUFFIX: &str = " precision reduced to maximum allowed, 6";

/// Whether a parser diagnostic is a time, timestamp or interval precision warning.
#[must_use]
pub fn is_timestamp_precision_warning(message: &str) -> bool {
    ["TIMESTAMP(", "TIME(", "INTERVAL("]
        .iter()
        .any(|kind| message.starts_with(kind))
        && message.ends_with(WARNING_SUFFIX)
}

pub(super) fn effective_timestamp_precision(precision: i32) -> i32 {
    precision.min(MAX_PRECISION)
}

/// A precision above 6 written on a time, timestamp or interval type, which PostgreSQL 18.6
/// reduces to 6 with a warning naming the type as `TIME(7) WITH TIME ZONE`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Over {
    written: i64,
    /// `TIME`, `TIMESTAMP` or `INTERVAL`
    kind: &'static str,
    zone: bool,
}

impl Over {
    /// The same type, read WITH TIME ZONE.
    pub(super) fn zoned(self) -> Self {
        Self { zone: true, ..self }
    }

    fn message(self) -> String {
        let zone = if self.zone { " WITH TIME ZONE" } else { "" };
        alloc::format!("{}({}){zone}{WARNING_SUFFIX}", self.kind, self.written)
    }
}

/// The warning kind and zone of a PG time or timestamp type name, as a cast spells it.
fn temporal_kind(base: &str) -> Option<(&'static str, bool)> {
    match base {
        "timestamp" => Some(("TIMESTAMP", false)),
        "timestamptz" => Some(("TIMESTAMP", true)),
        "time" => Some(("TIME", false)),
        "timetz" => Some(("TIME", true)),
        _ => None,
    }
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
            || spelling.is_none_or(|name| temporal_kind(&name.to_ascii_lowercase()).is_none())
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
        let Some((kind, zone)) = temporal_kind(base) else {
            return target;
        };
        if precision <= MAX_PRECISION {
            return target;
        }
        let over = Over {
            written: i64::from(precision),
            kind,
            zone,
        };
        self.notices.push(over.message());
        CastTarget::Named(alloc::format!("{base}({MAX_PRECISION})"))
    }

    /// A precision above 6 a cast or literal's type read, sent as the parser's warning.
    pub(super) fn note_precision_over(&mut self) {
        if let Some(message) = self.take_precision_message() {
            self.notices.push(message);
        }
    }

    /// The warning for a precision above 6 the type just read wrote, sent when it is bound.
    pub(super) fn take_precision_message(&mut self) -> Option<String> {
        self.timestamp_over.take().map(Over::message)
    }

    /// The `( n )` after a PG timestamp column type, consumed: the precision the column keeps.
    pub(super) fn take_timestamp_typmod(&mut self, schema: Option<&str>) -> Option<u8> {
        self.take_precision_typmod(schema, "TIMESTAMP")
    }

    /// The `( n )` after a PG time, timestamp or interval type of `kind`, consumed: the
    /// precision the type keeps. A written precision above 6 is noted in `timestamp_over` for
    /// the column's warning, or the cast's.
    pub(super) fn take_precision_typmod(
        &mut self,
        schema: Option<&str>,
        kind: &'static str,
    ) -> Option<u8> {
        let written = match self.tokens.get(self.pos..self.pos + 3) {
            Some([Token::LParen, Token::Integer(n), Token::RParen]) => Some(*n),
            _ => None,
        };
        let over = written.filter(|&n| {
            n > i64::from(MAX_PRECISION)
                && !self.older_release
                && !self.mysql_dialect
                && matches!(schema, None | Some("pg_catalog"))
        });
        let Some(n) = over else {
            return self.take_optional_paren_size();
        };
        self.pos += 3;
        self.timestamp_over = Some(Over {
            written: n,
            kind,
            zone: false,
        });
        Some(6)
    }

    /// The warning for the column whose type was just read, if its precision was over 6;
    /// `type_at` is the token its type name starts at.
    pub(super) fn take_precision_warning(&mut self, type_at: usize) -> Option<PrecisionWarning> {
        let over = self.timestamp_over.take()?;
        self.precision_warned = true;
        Some(PrecisionWarning {
            message: over.message(),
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

/// The notices `ALTER COLUMN … TYPE`s with a precision above 6 send, as PostgreSQL 18.6 sends
/// them: each type's warning placed at its type name as it is bound, then each again, unplaced,
/// as the new row is described. A placed one carries its position as
/// [`placed_notice`] writes it.
pub(super) fn retype_notices(
    warnings: &[PrecisionWarning],
    input: &str,
    offsets: &[usize],
    notices: &mut alloc::vec::Vec<String>,
) {
    for w in warnings {
        let at = offsets
            .get(w.token)
            .and_then(|&at| input.get(..at))
            .map(|before| before.chars().count() + 1);
        notices.push(match at {
            Some(at) => alloc::format!("{PLACED}{at}{PLACED}{}", w.message),
            None => w.message.clone(),
        });
    }
    notices.extend(warnings.iter().map(|w| w.message.clone()));
}

/// Marks a parser notice's statement position, which no message text holds.
const PLACED: char = '\u{1}';

/// A parser notice's message, and the 1-based character position it was placed at.
#[must_use]
pub fn placed_notice(notice: &str) -> (&str, Option<usize>) {
    let placed = notice
        .strip_prefix(PLACED)
        .and_then(|rest| rest.split_once(PLACED))
        .and_then(|(at, message)| Some((message, Some(at.parse().ok()?))));
    placed.unwrap_or((notice, None))
}

/// Gives each column or domain warning in `stmt` the character position of its type name in
/// `input`, whose tokens start at the byte `offsets`.
pub(super) fn place_precision_warnings(stmt: &mut Statement, input: &str, offsets: &[usize]) {
    let place_one = |w: &mut PrecisionWarning| {
        w.position = offsets
            .get(w.token)
            .and_then(|&at| input.get(..at))
            .map(|before| before.chars().count() + 1);
    };
    let place = |columns: &mut [ColumnDef]| {
        for w in columns
            .iter_mut()
            .filter_map(|c| c.precision_warning.as_mut())
        {
            place_one(w);
        }
    };
    match stmt {
        Statement::CreateTable(t) => place(&mut t.columns),
        Statement::CreateDomain(d) => d.precision_warning.iter_mut().for_each(&place_one),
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
