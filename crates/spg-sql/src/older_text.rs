//! Text a release before 9.2.0 stored, respelled where it enters so that
//! it reads the same by that release's rule and by this one's: that
//! release took `position(a, b)`, in any spelling, for `POSITION(a IN b)`.
//! What comes back is checked first, so an edit in the wrong place is
//! never kept.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::{
    AlterTableTarget, ColumnDef, CreateSchemaElement, Expr, PlPgSqlBlock, PlPgSqlStmt,
    PlPgSqlStmtKind, Statement,
};
use crate::lexer::{self, Token};
use crate::parser::older_calls::NeedleFirst;
use crate::parser::{self, ParseError};

/// What respelling a text gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Respelled {
    /// The text does not parse; no reader of it gets an answer from it.
    Unparsed,
    /// It holds no call the two readings differ on.
    Unchanged,
    /// The text to keep instead, and how many calls of the built-in and how
    /// many calls in FROM it holds, those in the bodies of the routines it
    /// creates counted.
    Text {
        text: String,
        expr_calls: usize,
        from_calls: usize,
    },
    /// It holds such calls, and no text was found that reads the same.
    Unverified { expr_calls: usize },
}

/// The text of one expression, as `parse_expression` reads it.
#[must_use]
pub fn expression(text: &str) -> Respelled {
    respell(Kind::Expression, text)
}

/// The text of one statement, as `parse_stored_statement` reads it.
#[must_use]
pub fn statement(text: &str) -> Respelled {
    respell(Kind::Statement, text)
}

/// The body of a `LANGUAGE sql` routine, as `parse_stored_statements` reads it.
#[must_use]
pub fn sql_body(text: &str) -> Respelled {
    respell(Kind::SqlBody, text)
}

/// The body of a `LANGUAGE plpgsql` routine, as `parse_function_body` reads it.
#[must_use]
pub fn plpgsql_body(text: &str) -> Respelled {
    respell(Kind::PlPgSqlBody, text)
}

/// Whether `text` holds a call of the built-in as a respelled text writes
/// it, `POSITION((a) IN (b))`, with what stood between the tokens of the
/// call it was: in the text itself or in a literal of it.
#[must_use]
pub fn holds_respelled_call(text: &str) -> bool {
    if !text.contains("POSITION") {
        return false;
    }
    let Ok((tokens, offsets)) = lexer::tokenize_stored_with_offsets(text) else {
        return false;
    };
    let opens = |i: usize| matches!(tokens.get(i), Some(Token::LParen));
    tokens.iter().enumerate().any(|(i, token)| match token {
        Token::String(s) => holds_respelled_call(s),
        Token::Ident(_) if text[offsets[i]..].starts_with("POSITION") && opens(i + 1) => {
            let all = (offsets.get(i + 2)).is_some_and(|at| {
                (text.get(*at..*at + 3)).is_some_and(|w| w.eq_ignore_ascii_case("all"))
            });
            opens(i + 2 + usize::from(all))
        }
        _ => false,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Expression,
    Statement,
    SqlBody,
    PlPgSqlBody,
}

enum Tree {
    Expression(Expr),
    Statement(Box<Statement>),
    SqlBody(Vec<Statement>),
    PlPgSqlBody(PlPgSqlBlock),
}

type Read = (Tree, Option<Box<NeedleFirst>>);

fn read(kind: Kind, text: &str, needle_first: bool) -> Result<Read, ParseError> {
    Ok(match kind {
        Kind::Expression => {
            let (e, seen) = parser::statement_text::parse_expression_read(text, needle_first)?;
            (Tree::Expression(e), seen)
        }
        Kind::Statement => {
            let (s, seen) = parser::statement_text::parse_stored_read(text, needle_first)?;
            (Tree::Statement(Box::new(s)), seen)
        }
        Kind::SqlBody => {
            let (all, seen) = parser::script::parse_all(text, true, &[], needle_first)?;
            (Tree::SqlBody(all), seen)
        }
        Kind::PlPgSqlBody => {
            let read = (false, needle_first);
            let (b, seen) = parser::plpgsql_body::parse_plpgsql_body(text, true, &[], read)?;
            (Tree::PlPgSqlBody(b), seen)
        }
    })
}

fn respell(kind: Kind, text: &str) -> Respelled {
    let Ok((mut tree, Some(seen))) = read(kind, text, true) else {
        return Respelled::Unparsed;
    };
    let (expr_calls, from_calls) = seen.calls();
    if seen.unverified.is_some() {
        return Respelled::Unverified { expr_calls };
    }
    let Some(edited) = seen.respelled() else {
        return Respelled::Unchanged;
    };
    let printed = match &tree {
        Tree::Expression(e) => Some(e.to_string()),
        Tree::Statement(s) => Some(s.to_string()),
        Tree::SqlBody(_) | Tree::PlPgSqlBody(_) => None,
    };
    forget_source(&mut tree);
    let checked = core::iter::once(edited)
        .chain(printed)
        .find(|candidate| reads_as(kind, candidate, &tree));
    match checked {
        Some(text) => Respelled::Text {
            text,
            expr_calls,
            from_calls,
        },
        None => Respelled::Unverified { expr_calls },
    }
}

/// Whether `candidate`, read as a client's, is `tree`, which has forgotten
/// its source.
fn reads_as(kind: Kind, candidate: &str, tree: &Tree) -> bool {
    let Ok((mut read, _)) = read(kind, candidate, false) else {
        return false;
    };
    forget_source(&mut read);
    match (&read, tree) {
        (Tree::Expression(a), Tree::Expression(b)) => a == b,
        (Tree::Statement(a), Tree::Statement(b)) => a == b,
        (Tree::SqlBody(a), Tree::SqlBody(b)) => a == b,
        (Tree::PlPgSqlBody(a), Tree::PlPgSqlBody(b)) => a == b,
        _ => false,
    }
}

/// Clear what a tree copies from its text or points into it with. The body
/// of a routine it creates is not entered: its literal was respelled by
/// itself, and both trees hold the block of the same bytes.
fn forget_source(tree: &mut Tree) {
    match tree {
        Tree::Expression(_) => {}
        Tree::Statement(s) => forget_in_statement(s),
        Tree::SqlBody(all) => all.iter_mut().for_each(forget_in_statement),
        Tree::PlPgSqlBody(b) => forget_in_block(b),
    }
}

fn forget_in_block(b: &mut PlPgSqlBlock) {
    for d in &mut b.declarations {
        d.default_text = None;
    }
    forget_in_list(&mut b.statements);
    for h in &mut b.exception_handlers {
        forget_in_list(&mut h.body);
    }
}

fn forget_in_list(list: &mut [PlPgSqlStmt]) {
    for s in list {
        s.line = 0;
        s.text = None;
        forget_in_kind(&mut s.kind);
    }
}

fn forget_in_kind(kind: &mut PlPgSqlStmtKind) {
    use PlPgSqlStmtKind as K;
    match kind {
        K::Block(b) => forget_in_block(b),
        K::If {
            branches,
            else_branch,
        } => {
            for (_, body) in branches {
                forget_in_list(body);
            }
            forget_in_list(else_branch);
        }
        K::Case {
            branches,
            else_branch,
            ..
        } => {
            for (_, body) in branches {
                forget_in_list(body);
            }
            if let Some(body) = else_branch {
                forget_in_list(body);
            }
        }
        K::While { body, .. }
        | K::ForRange { body, .. }
        | K::ForEach { body, .. }
        | K::Loop { body, .. }
        | K::ForCursor { body, .. }
        | K::ForExecute { body, .. } => forget_in_list(body),
        K::ForQuery { query, body, .. } => {
            forget_in_statement(query);
            forget_in_list(body);
        }
        K::EmbeddedSql(s) | K::DmlInto { stmt: s, .. } => forget_in_statement(s),
        K::Assign { .. }
        | K::SelectInto { .. }
        | K::Return(_)
        | K::ReturnNext(_)
        | K::ReturnNextOut
        | K::ReturnQuery(_)
        | K::ReturnQueryExecute { .. }
        | K::Raise { .. }
        | K::GetDiagnostics { .. }
        | K::Assert { .. }
        | K::Exit { .. }
        | K::Continue { .. }
        | K::ExecuteDynamic { .. }
        | K::Cursor(_) => {}
    }
}

/// A precision warning names a token of the text it was parsed from.
fn forget_in_statement(s: &mut Statement) {
    let columns = |columns: &mut [ColumnDef]| {
        let warned = columns
            .iter_mut()
            .filter_map(|c| c.precision_warning.as_mut());
        for w in warned {
            (w.token, w.position) = (0, None);
        }
    };
    match s {
        Statement::CreateTable(t) => columns(&mut t.columns),
        Statement::CreateDomain(d) => {
            if let Some(w) = &mut d.precision_warning {
                (w.token, w.position) = (0, None);
            }
        }
        Statement::AlterTable(a) => {
            for target in &mut a.targets {
                if let AlterTableTarget::AddColumn { column, .. } = target {
                    columns(core::slice::from_mut(column));
                }
            }
        }
        Statement::CreateSchema(s) => {
            for element in &mut s.elements {
                if let CreateSchemaElement::Table(t) = element {
                    columns(&mut t.columns);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
