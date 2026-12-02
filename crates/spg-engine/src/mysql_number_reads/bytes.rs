//! The expressions that answer a binary string, and where one is read as
//! its characters rather than as a number.

use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem};
use spg_storage::{ColumnSchema, DataType};

use super::Scope;
use super::kind::{BYTES_SHOWN, Kind, wrap};
use crate::eval::functions::mysql_binary_strings;

/// `x'31'`, which is the number its bytes are.
pub(crate) fn is_literal(e: &Expr) -> bool {
    matches!(e, Expr::Cast { expr, target: CastTarget::Named(n) }
        if n == "bytea" && matches!(**expr, Expr::Literal(_)))
}

/// A call that answers a binary string whatever it is given.
pub(super) fn made(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, .. }
        if mysql_binary_strings::MADE.iter().any(|m| name.eq_ignore_ascii_case(m)))
}

impl Scope<'_> {
    pub(super) fn named(&self, name: &str) -> Option<&ColumnSchema> {
        self.cols.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// A subquery that answers a binary string, as its characters to a
    /// numeric column: beside a literal it would be the number its bytes are.
    pub(super) fn given(&self, e: &mut Expr, col: Option<&ColumnSchema>) {
        let numeric =
            col.is_some_and(|c| c.ty == DataType::Year || crate::eval::is_numeric_type(c.ty));
        let Expr::ScalarSubquery(q) = &*e else {
            return;
        };
        let [SelectItem::Expr { expr, .. }] = q.items.as_slice() else {
            return;
        };
        let cols = self.columns_of(q, self.ctes);
        let inside = Scope {
            cols: &cols,
            ..*self
        };
        let kind = inside.kind(expr);
        if numeric && matches!(kind, Some(Kind::Binary | Kind::Blob)) {
            wrap(e, CastTarget::Named(BYTES_SHOWN.into()));
        }
    }

    /// The string `e` answers when it is made of strings, or picked from
    /// values one of which is.
    pub(super) fn joined(&self, e: &Expr) -> Option<Kind> {
        let kind = |a: &Expr| match self.kind(a) {
            Some(Kind::Ordinal) => None,
            None => is_literal(a).then_some(Kind::Binary),
            k => k,
        };
        let picked = |of: &mut dyn Iterator<Item = &Expr>| of.filter_map(kind).max();
        // these read their string as a number themselves, and warn of nothing
        let quiet = |args: &[Expr]| {
            picked(&mut args.iter()).map(|k| match k {
                Kind::Binary => Kind::Blob,
                Kind::Plain => Kind::Text,
                k => k,
            })
        };
        match e {
            Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
                "if" => picked(&mut args.iter().skip(1)),
                "nullif" => args.first().and_then(kind),
                "any_value" | "coalesce" | "greatest" | "ifnull" | "least" | "max" | "min" => {
                    quiet(args)
                }
                n if mysql_binary_strings::answers_strings(n) => picked(&mut args.iter())
                    .filter(|k| matches!(k, Kind::Binary | Kind::Blob))
                    .and(Some(Kind::Binary)),
                _ => None,
            },
            Expr::Case {
                branches,
                else_branch,
                ..
            } => picked(
                &mut branches
                    .iter()
                    .map(|(_, then)| then)
                    .chain(else_branch.as_deref()),
            ),
            _ => None,
        }
    }

    /// A binary string a date or time meets, as its characters.
    pub(super) fn read_dates(&self, lhs: &mut Expr, rhs: &mut Expr) {
        if self.is_temporal(rhs) {
            self.characters(lhs);
        } else if self.is_temporal(lhs) {
            self.characters(rhs);
        }
    }

    pub(super) fn is_temporal(&self, e: &Expr) -> bool {
        matches!(e, Expr::Literal(Literal::Interval { .. }))
            || matches!(
                crate::describe::describe_expr_type(e, self.cols),
                Some(
                    DataType::Date
                        | DataType::Time
                        | DataType::Timestamp
                        | DataType::Timestamptz
                        | DataType::Interval
                )
            )
    }

    /// `e`, when it is a binary string, as its characters.
    pub(super) fn characters(&self, e: &mut Expr) {
        if matches!(self.kind(e), Some(Kind::Binary | Kind::Blob)) {
            wrap(e, CastTarget::Text);
        }
    }
}
