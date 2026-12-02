//! How each kind of string is read as a number, and the casts that do it.

use alloc::boxed::Box;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};

/// The cast target that reads a string as a DOUBLE and warns of nothing:
/// a spelling no parsed cast has, as a type's name is folded.
pub(crate) const QUIET_DOUBLE: &str = "Float8";

/// The cast target that reads a binary string as a number's text: its
/// characters, and a byte past ASCII as `\xC8`, as the warnings show it.
pub(crate) const BYTES_SHOWN: &str = "Varchar";

/// How a string is read as a number; of several, the last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// An ENUM or SET column, which arithmetic reads as its number.
    Ordinal,
    /// A VARCHAR, a CHAR or an expression, which evaluation reads in place.
    Plain,
    /// A BINARY or VARBINARY column.
    Binary,
    /// A TEXT column.
    Text,
    /// A BLOB column.
    Blob,
}

pub(super) fn wrap(e: &mut Expr, target: CastTarget) {
    let inner = core::mem::replace(e, Expr::Literal(Literal::Null));
    *e = Expr::Cast {
        expr: Box::new(inner),
        target,
    };
}

pub(super) fn as_double(e: &mut Expr, kind: Kind) {
    if kind == Kind::Ordinal {
        let column = core::mem::replace(e, Expr::Literal(Literal::Null));
        *e = Expr::Binary {
            lhs: Box::new(column),
            op: BinOp::Add,
            rhs: Box::new(Expr::Literal(Literal::Integer(0))),
        };
    }
    if matches!(kind, Kind::Blob | Kind::Binary) {
        wrap(e, CastTarget::Named(BYTES_SHOWN.into()));
    }
    let quiet = matches!(kind, Kind::Text | Kind::Blob);
    wrap(
        e,
        if quiet {
            CastTarget::Named(QUIET_DOUBLE.into())
        } else {
            CastTarget::Float
        },
    );
}
