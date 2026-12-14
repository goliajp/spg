//! A row constructor where MySQL wants one value. MySQL takes `(a, b)` and
//! `ROW(a, b)` only beside another row; a test of one, `(a, b) IS …`, it
//! refuses with "Operand should contain 1 column(s)". PostgreSQL tests each
//! field, and a statement from an older release replays as it did then.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr};

/// MySQL's sentence, which the MySQL wire reports as errno 1241.
pub const ROW_OPERAND: &str = "Operand should contain 1 column(s)";

impl Parser {
    /// The `row` value `(a, b, …)` or `ROW(a, b, …)` reads as.
    pub(super) fn row_value(row: Vec<Expr>) -> Expr {
        Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from("row"),
            args: row,
        }
    }

    /// `(a, b, …) IS …`: a test of a row, which MySQL refuses.
    pub(super) fn row_test(&self) -> Result<(), ParseError> {
        if self.mysql_dialect && !self.older_release {
            return Err(self.err(String::from(ROW_OPERAND)));
        }
        Ok(())
    }
}
