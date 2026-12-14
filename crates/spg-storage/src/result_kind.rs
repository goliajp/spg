//! What a result column is read from, which MySQL's column definition
//! tells apart and PG's does not.

/// What a projected column is: MySQL 9.7 declares an integer or truth
/// value an expression computes BIGINT and flags a number that is not read
/// from a column BINARY. Runtime only: a table's column is a `Column`, and
/// it is not persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResultKind {
    /// Read from a column, of the column's type.
    #[default]
    Column,
    /// Not a column but of its operand's type: `max(i)`, `(select i …)`.
    Kept,
    /// Computed by an expression.
    Computed,
    /// A computed GROUP BY key, read back as a column of the grouping.
    GroupedComputed,
    NullLiteral,
    /// A MySQL string an expression computes, sent as this column type.
    MysqlString(u8),
}

impl ResultKind {
    /// The kind of a projected expression. A column reference is a
    /// `Column`, whose own kind the caller carries.
    #[must_use]
    pub fn of(expr: &spg_sql::ast::Expr) -> Self {
        use spg_sql::ast::{Expr, Literal, SelectItem};
        match expr {
            Expr::Column(_) => Self::Column,
            Expr::Literal(Literal::Null) => Self::NullLiteral,
            Expr::FunctionCall { name, args, .. }
                if matches!(name.as_str(), "min" | "max")
                    && matches!(args.as_slice(), [Expr::Column(_)]) =>
            {
                Self::Kept
            }
            Expr::ScalarSubquery(q) => match q.items.as_slice() {
                [SelectItem::Expr { expr, .. }] => match Self::of(expr) {
                    Self::Column | Self::GroupedComputed => Self::Kept,
                    kind => kind,
                },
                _ => Self::Computed,
            },
            _ => Self::Computed,
        }
    }

    /// An integer or truth value of this kind is MySQL's BIGINT.
    #[must_use]
    pub fn widens(self) -> bool {
        matches!(self, Self::Computed | Self::GroupedComputed)
    }

    /// A number of this kind carries MySQL's BINARY flag.
    #[must_use]
    pub fn binary_number(self) -> bool {
        matches!(self, Self::Kept | Self::Computed | Self::NullLiteral)
    }
}
