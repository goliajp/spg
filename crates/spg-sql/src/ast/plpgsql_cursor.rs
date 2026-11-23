//! PL/pgSQL's cursors.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{CursorDirection, Expr, SelectStatement, Statement, quote_ident};

/// `c [NO SCROLL] CURSOR [(args)] FOR query`, a bound cursor variable.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorDecl {
    /// each argument's name and its type as written
    pub params: Vec<(String, String)>,
    pub scroll: Option<bool>,
    pub query: SelectStatement,
}

/// What an OPEN opens.
#[derive(Debug, Clone, PartialEq)]
pub enum CursorSource {
    /// `OPEN c [(args)]`: the variable's own query, the arguments in its
    /// order.
    Bound { decl: CursorDecl, args: Vec<Expr> },
    /// `OPEN r [NO SCROLL] FOR query`
    Query {
        scroll: Option<bool>,
        query: Statement,
    },
    /// `OPEN r [NO SCROLL] FOR EXECUTE text [USING …]`
    Execute {
        scroll: Option<bool>,
        sql: Expr,
        using: Vec<Expr>,
    },
}

/// The direction of a FETCH or MOVE, its count any expression.
#[derive(Debug, Clone, PartialEq)]
pub enum CursorStep {
    Fixed(CursorDirection),
    Absolute(Expr),
    Relative(Expr),
    Forward(Expr),
    Backward(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CursorStmt {
    Open {
        cursor: String,
        source: Box<CursorSource>,
    },
    Fetch {
        cursor: String,
        step: CursorStep,
        into: String,
    },
    Move {
        cursor: String,
        step: CursorStep,
    },
    Close {
        cursor: String,
    },
}

fn scroll_word(scroll: Option<bool>) -> &'static str {
    match scroll {
        Some(true) => "SCROLL ",
        Some(false) => "NO SCROLL ",
        None => "",
    }
}

fn commas<T: fmt::Display>(
    f: &mut fmt::Formatter<'_>,
    items: impl IntoIterator<Item = T>,
) -> fmt::Result {
    for (i, item) in items.into_iter().enumerate() {
        write!(f, "{}{item}", if i == 0 { "" } else { ", " })?;
    }
    Ok(())
}

impl fmt::Display for CursorDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}CURSOR ", scroll_word(self.scroll))?;
        if !self.params.is_empty() {
            f.write_str("(")?;
            let shown = self.params.iter();
            commas(
                f,
                shown.map(|(n, t)| alloc::format!("{} {t}", quote_ident(n))),
            )?;
            f.write_str(") ")?;
        }
        write!(f, "FOR {}", self.query)
    }
}

impl fmt::Display for CursorStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(d) => write!(f, "{d}"),
            Self::Absolute(e) => write!(f, "ABSOLUTE {e}"),
            Self::Relative(e) => write!(f, "RELATIVE {e}"),
            Self::Forward(e) => write!(f, "FORWARD {e}"),
            Self::Backward(e) => write!(f, "BACKWARD {e}"),
        }
    }
}

/// `(args)`, nothing when there are none.
pub(super) fn write_args(f: &mut fmt::Formatter<'_>, args: &[Expr]) -> fmt::Result {
    if args.is_empty() {
        return Ok(());
    }
    f.write_str("(")?;
    commas(f, args)?;
    f.write_str(")")
}

pub(super) fn write_using(f: &mut fmt::Formatter<'_>, using: &[Expr]) -> fmt::Result {
    if using.is_empty() {
        return Ok(());
    }
    f.write_str(" USING ")?;
    commas(f, using)
}

impl fmt::Display for CursorStmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { cursor, source } => {
                write!(f, "OPEN {cursor}")?;
                match &**source {
                    CursorSource::Bound { args, .. } => write_args(f, args),
                    CursorSource::Query { scroll, query } => {
                        write!(f, " {}FOR {query}", scroll_word(*scroll))
                    }
                    CursorSource::Execute { scroll, sql, using } => {
                        write!(f, " {}FOR EXECUTE {sql}", scroll_word(*scroll))?;
                        write_using(f, using)
                    }
                }
            }
            Self::Fetch { cursor, step, into } => {
                write!(f, "FETCH {step} FROM {cursor} INTO {into}")
            }
            Self::Move { cursor, step } => write!(f, "MOVE {step} FROM {cursor}"),
            Self::Close { cursor } => write!(f, "CLOSE {cursor}"),
        }
    }
}
