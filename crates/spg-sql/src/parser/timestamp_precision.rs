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

/// [`super::parse_noting_leaving_collations`], its notices also carrying each `ALTER COLUMN …
/// TYPE` precision warning, which [`retype_notice`] reads: PostgreSQL 18.6 sends that warning
/// as it binds the type, after it finds the table and the column, so the engine places and
/// sends it as it runs the statement. Each bare type name `types` lists is read as the user
/// type of that name in the schema paired with it, which the session's search path finds
/// ahead of `pg_catalog`.
///
/// # Errors
/// Returns the same lexical and syntax errors as [`super::parse_statement_noting`].
pub fn parse_noting_placed(
    input: &str,
    dialect: crate::lexer::Dialect,
    (readonly, logged): (bool, bool),
    (collations, types): (&[String], &[(String, String)]),
) -> Result<(Statement, alloc::vec::Vec<String>), super::ParseError> {
    let read = super::statement_text::Reading {
        readonly: readonly && !dialect.speaks_mysql,
        collations: (!logged).then_some(collations),
        types,
    };
    super::statement_text::parse_noting(input, dialect, read, true)
}

/// Each retyped column's warning, as `\u{1}position\u{1}column\u{1}message` with the
/// 1-based character position of its type name.
pub(super) fn retype_notices(
    warnings: &[(String, PrecisionWarning)],
    input: &str,
    offsets: &[usize],
    notices: &mut alloc::vec::Vec<String>,
) {
    for (column, w) in warnings {
        let at = offsets
            .get(w.token)
            .and_then(|&at| input.get(..at))
            .map(|before| before.chars().count() + 1);
        if let Some(at) = at {
            notices.push(alloc::format!(
                "{RETYPED}{at}{RETYPED}{column}{RETYPED}{}",
                w.message
            ));
        }
    }
}

/// Marks a retyped column's notice, which no message text holds.
const RETYPED: char = '\u{1}';

/// A notice [`parse_noting_placed`] returns for a retyped column: the 1-based character
/// position of its type name, the column, and the message.
#[must_use]
pub fn retype_notice(notice: &str) -> Option<(usize, &str, &str)> {
    let mut parts = notice.strip_prefix(RETYPED)?.splitn(3, RETYPED);
    let at = parts.next()?.parse().ok()?;
    Some((at, parts.next()?, parts.next()?))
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
