//! A `JSON_TABLE(…)` FROM item and its COLUMNS list as the text it is
//! stored as.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{ColumnTypeName, Expr, quote_ident};

/// v7.39 (round 205) — a `JSON_TABLE` FROM item.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonTable {
    /// The document expression (jsonb/json/text). May reference outer
    /// columns → implicit LATERAL.
    pub doc: Box<Expr>,
    /// The row-pattern jsonpath (the 2nd JSON_TABLE argument); each
    /// match is one row's context item.
    pub row_path: String,
    /// The COLUMNS list (regular columns, FOR ORDINALITY, NESTED).
    pub columns: Vec<JsonTableColumn>,
    /// `PASSING <expr> AS <name>` variables, folded into jsonpath `$name`.
    pub passing: Vec<(String, Expr)>,
    /// The top-level `ON ERROR`, which a path error of the table answers:
    /// `Null` where none is written (no rows), `Error` or `EmptyArray`.
    pub on_error: JsonTableOnBehavior,
}

/// A column's wrapper clause, `Unspecified` where none is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonWrapper {
    Unspecified,
    Without,
    Unconditional,
    Conditional,
}

/// v7.39 (round 205) — one entry in a JSON_TABLE (or NESTED) COLUMNS list.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonTableColumn {
    /// `<name> FOR ORDINALITY` — 1-based counter within this level.
    Ordinality { name: String },
    /// `<name> <type> [FORMAT JSON] PATH '<p>' [wrapper] [quotes]
    /// [<b> ON EMPTY] [<b> ON ERROR]`, or `<name> <type> EXISTS [PATH
    /// '<p>'] [<b> ON ERROR]`.
    Regular {
        name: String,
        ty: ColumnTypeName,
        /// The column jsonpath; defaults to `$.<name>` when `PATH` omitted.
        path: String,
        /// `EXISTS [PATH …]` — the column is a boolean "did the path match".
        exists: bool,
        /// `FORMAT JSON` — the column reads as JSON_QUERY reads.
        format_json: bool,
        wrapper: JsonWrapper,
        /// `KEEP QUOTES` (`false`) or `OMIT QUOTES` (`true`), if written.
        omit_quotes: Option<bool>,
        /// Behaviour when the path matches nothing (default NULL).
        on_empty: JsonTableOnBehavior,
        /// Behaviour when the path or the coercion fails.
        on_error: JsonTableOnBehavior,
    },
    /// `NESTED PATH '<p>' COLUMNS (...)` — a child level joined per parent
    /// row like a LEFT JOIN (a parent with no nested match still emits one
    /// row, nested cols NULL).
    Nested {
        path: String,
        columns: Vec<JsonTableColumn>,
    },
}

/// v7.39 (round 205) — an ON EMPTY / ON ERROR clause; `Null` also where
/// none is written, the column's default then applying.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonTableOnBehavior {
    Null,
    Error,
    EmptyArray,
    EmptyObject,
    True,
    False,
    Unknown,
    Default(Box<Expr>),
}

impl JsonTable {
    /// Every expression the item carries: the document, what it passes, and
    /// each DEFAULT of its columns, nested ones too, and of its own ON ERROR.
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        let Self {
            doc,
            row_path: _,
            columns,
            passing,
            on_error,
        } = self;
        let mut all = Vec::from([&**doc]);
        all.extend(passing.iter().map(|(_, e)| e));
        columns.iter().for_each(|c| c.defaults(&mut all));
        all.extend(on_error.default_expr());
        all.into_iter()
    }

    /// The mutable twin of [`Self::exprs`].
    pub fn exprs_mut(&mut self) -> impl Iterator<Item = &mut Expr> {
        let Self {
            doc,
            row_path: _,
            columns,
            passing,
            on_error,
        } = self;
        let mut all = Vec::from([&mut **doc]);
        all.extend(passing.iter_mut().map(|(_, e)| e));
        columns.iter_mut().for_each(|c| c.defaults_mut(&mut all));
        all.extend(on_error.default_expr_mut());
        all.into_iter()
    }
}

impl JsonTableColumn {
    fn defaults<'a>(&'a self, into: &mut Vec<&'a Expr>) {
        match self {
            Self::Ordinality { name: _ } => {}
            Self::Regular {
                name: _,
                ty: _,
                path: _,
                exists: _,
                format_json: _,
                wrapper: _,
                omit_quotes: _,
                on_empty,
                on_error,
            } => into.extend(
                [on_empty, on_error]
                    .into_iter()
                    .filter_map(|b| b.default_expr()),
            ),
            Self::Nested { path: _, columns } => columns.iter().for_each(|c| c.defaults(into)),
        }
    }

    fn defaults_mut<'a>(&'a mut self, into: &mut Vec<&'a mut Expr>) {
        match self {
            Self::Ordinality { name: _ } => {}
            Self::Regular {
                name: _,
                ty: _,
                path: _,
                exists: _,
                format_json: _,
                wrapper: _,
                omit_quotes: _,
                on_empty,
                on_error,
            } => {
                into.extend(
                    [on_empty, on_error]
                        .into_iter()
                        .filter_map(|b| b.default_expr_mut()),
                );
            }
            Self::Nested { path: _, columns } => {
                columns.iter_mut().for_each(|c| c.defaults_mut(into));
            }
        }
    }
}

impl JsonTableOnBehavior {
    fn default_expr(&self) -> Option<&Expr> {
        match self {
            Self::Default(e) => Some(e),
            Self::Null
            | Self::Error
            | Self::EmptyArray
            | Self::EmptyObject
            | Self::True
            | Self::False
            | Self::Unknown => None,
        }
    }

    fn default_expr_mut(&mut self) -> Option<&mut Expr> {
        match self {
            Self::Default(e) => Some(e),
            Self::Null
            | Self::Error
            | Self::EmptyArray
            | Self::EmptyObject
            | Self::True
            | Self::False
            | Self::Unknown => None,
        }
    }

    /// The keyword it is written with, `None` for DEFAULT.
    #[must_use]
    pub fn keyword(&self) -> Option<&'static str> {
        Some(match self {
            Self::Null => "NULL",
            Self::Error => "ERROR",
            Self::EmptyArray => "EMPTY ARRAY",
            Self::EmptyObject => "EMPTY OBJECT",
            Self::True => "TRUE",
            Self::False => "FALSE",
            Self::Unknown => "UNKNOWN",
            Self::Default(_) => return None,
        })
    }
}

/// ` <b> ON <on>` unless `b` is the unwritten default.
pub(super) fn fmt_behavior(
    f: &mut fmt::Formatter<'_>,
    b: &JsonTableOnBehavior,
    on: &str,
) -> fmt::Result {
    match b {
        JsonTableOnBehavior::Null => Ok(()),
        JsonTableOnBehavior::Default(e) => write!(f, " DEFAULT {e} ON {on}"),
        other => write!(f, " {} ON {on}", other.keyword().unwrap_or("")),
    }
}

/// v7.39 (round 205) — render a JSON_TABLE COLUMNS list (recursive
/// for NESTED). Kept close to the parser's grammar so it re-parses.
pub(super) fn fmt_json_table_columns(
    f: &mut fmt::Formatter<'_>,
    cols: &[JsonTableColumn],
) -> fmt::Result {
    for (i, c) in cols.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        match c {
            JsonTableColumn::Ordinality { name } => {
                write!(f, "{} FOR ORDINALITY", quote_ident(name))?;
            }
            JsonTableColumn::Nested { path, columns } => {
                write!(f, "NESTED PATH '{path}' COLUMNS (")?;
                fmt_json_table_columns(f, columns)?;
                f.write_str(")")?;
            }
            JsonTableColumn::Regular {
                name,
                ty,
                path,
                exists,
                format_json,
                wrapper,
                omit_quotes,
                on_empty,
                on_error,
            } => {
                write!(f, "{} {ty}", quote_ident(name))?;
                if *format_json {
                    f.write_str(" FORMAT JSON")?;
                }
                if *exists {
                    write!(f, " EXISTS PATH '{path}'")?;
                } else {
                    write!(f, " PATH '{path}'")?;
                }
                f.write_str(match wrapper {
                    JsonWrapper::Unspecified => "",
                    JsonWrapper::Without => " WITHOUT WRAPPER",
                    JsonWrapper::Unconditional => " WITH UNCONDITIONAL WRAPPER",
                    JsonWrapper::Conditional => " WITH CONDITIONAL WRAPPER",
                })?;
                match omit_quotes {
                    Some(true) => f.write_str(" OMIT QUOTES")?,
                    Some(false) => f.write_str(" KEEP QUOTES")?,
                    None => {}
                }
                fmt_behavior(f, on_empty, "EMPTY")?;
                fmt_behavior(f, on_error, "ERROR")?;
            }
        }
    }
    Ok(())
}
