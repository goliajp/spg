//! `CREATE [OR REPLACE] {FUNCTION | PROCEDURE}`, and which of the two
//! kinds of body it was given.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{
    FunctionArg, FunctionArgMode, FunctionArgType, FunctionAttrs, FunctionBody, FunctionReturn,
    RoutineAction, quote_ident,
};

/// How a routine's body was written. PostgreSQL 18.6 parses a SQL-standard
/// body when the routine is made and keeps its names as oids, so it follows
/// a rename; a string body is kept as text and parsed at each call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyForm {
    /// `AS '…'` / `AS $$…$$`
    Text,
    /// `RETURN <expr>`, kept as the text `SELECT <expr>`
    Return,
    /// `BEGIN ATOMIC …; END`, kept as its statements, one per line
    Atomic,
}

impl BodyForm {
    /// a SQL-standard body, `RETURN` or `BEGIN ATOMIC`
    #[must_use]
    pub const fn is_standard(self) -> bool {
        !matches!(self, Self::Text)
    }
}

/// v7.12.4 — `CREATE [OR REPLACE] FUNCTION`; `CREATE PROCEDURE` too.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateFunctionStatement {
    pub name: String,
    /// `OR REPLACE`: an existing routine of this signature is overwritten.
    pub or_replace: bool,
    pub args: Vec<FunctionArg>,
    /// `RETURNS …`, or [`FunctionReturn::Procedure`] for a procedure.
    pub returns: FunctionReturn,
    /// `LANGUAGE`, written before or after the body.
    pub language: String,
    pub body: FunctionBody,
    /// how the body was written
    pub body_form: BodyForm,
    /// `IMMUTABLE` / `STRICT` / `PARALLEL SAFE` / `SECURITY DEFINER` /
    /// `LEAKPROOF` / `COST` / `ROWS`, on either side of the body.
    pub attrs: FunctionAttrs,
    /// the `SET` / `RESET` clauses, in the order written
    pub settings: Vec<RoutineAction>,
}

impl fmt::Display for CreateFunctionStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CREATE ")?;
        if self.or_replace {
            f.write_str("OR REPLACE ")?;
        }
        let procedure = self.returns == FunctionReturn::Procedure;
        let kind = if procedure { "PROCEDURE" } else { "FUNCTION" };
        write!(f, "{kind} {}(", quote_ident(&self.name))?;
        for (i, arg) in self.args.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            match arg.mode {
                FunctionArgMode::In => {}
                FunctionArgMode::Out => f.write_str("OUT ")?,
                FunctionArgMode::InOut => f.write_str("INOUT ")?,
                FunctionArgMode::Variadic => f.write_str("VARIADIC ")?,
            }
            if let Some(name) = &arg.name {
                write!(f, "{} ", quote_ident(name))?;
            }
            match &arg.ty {
                FunctionArgType::Typed(t) => write!(f, "{t}")?,
                FunctionArgType::Raw(s) => f.write_str(s)?,
            }
            if let Some(d) = &arg.default {
                write!(f, " DEFAULT {d}")?;
            }
        }
        f.write_str(")")?;
        match &self.returns {
            FunctionReturn::Trigger => f.write_str(" RETURNS TRIGGER")?,
            FunctionReturn::Void => f.write_str(" RETURNS VOID")?,
            FunctionReturn::Type(t) => write!(f, " RETURNS {t}")?,
            FunctionReturn::Other(s) => write!(f, " RETURNS {s}")?,
            FunctionReturn::Procedure => {}
        }
        write!(f, " LANGUAGE {}", self.language)?;
        // the body deparses as it was written, which is what `pg_dump` has
        // to emit for the routine to restore as itself
        let text = match &self.body {
            FunctionBody::PlPgSql { src, .. } => src,
            FunctionBody::Raw(s) => s,
        };
        match self.body_form {
            BodyForm::Text => write!(f, " AS $${text}$$"),
            BodyForm::Return => {
                let expr = text.strip_prefix("SELECT ").unwrap_or(text);
                write!(f, " RETURN {expr}")
            }
            BodyForm::Atomic => write!(f, " BEGIN ATOMIC {text}; END"),
        }
    }
}
