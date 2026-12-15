//! The body of a MySQL trigger, `FOR EACH ROW SET NEW.c = …` or a
//! `BEGIN … END` of such statements: the assignments it makes, in order,
//! and its text as written, which MySQL shows back and runs again.

use alloc::string::String;
use alloc::vec::Vec;

use crate::ast::Expr;

/// One `SET NEW.c = value`: `row` is the row named as written (`NEW`,
/// `OLD`), empty when the target names none, `column` the column of it.
#[derive(Debug, Clone, PartialEq)]
pub struct MysqlTriggerSet {
    pub row: String,
    pub column: String,
    pub value: Expr,
}

/// `DEFINER = user@host`, whose privileges the trigger runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definer {
    pub user: String,
    pub host: String,
}

impl core::fmt::Display for Definer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let quoted = |s: &str| s.replace('`', "``");
        write!(f, "`{}`@`{}`", quoted(&self.user), quoted(&self.host))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MysqlTriggerBody {
    /// `None` for the account that makes the trigger.
    pub definer: Option<Definer>,
    pub text: String,
    pub sets: Vec<MysqlTriggerSet>,
}
