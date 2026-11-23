//! An EXIT or CONTINUE PostgreSQL 18.6 refuses when it compiles a body:
//! outside any loop, or naming a label no block or loop around it has.

use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::Token;
use crate::parser::ParseError;

/// The first EXIT or CONTINUE that no enclosing loop or label answers.
pub(crate) fn misplaced_jump(
    block: &crate::ast::PlPgSqlBlock,
    src: &str,
) -> Result<(), ParseError> {
    use crate::ast::{PlPgSqlBlock, PlPgSqlStmt, PlPgSqlStmtKind as K};
    /// Where a statement stands: inside a loop or not, and the labels
    /// around it, each with whether it is a loop's.
    struct Around {
        in_loop: bool,
        labels: Vec<(String, bool)>,
    }
    /// The problem, the keyword it is on (EXIT / CONTINUE), how many of
    /// that keyword came before, and whether the error points at its label.
    type Found = (String, &'static str, usize, bool);
    fn walk(stmts: &[PlPgSqlStmt], at: &mut Around, seen: &mut [usize; 2]) -> Option<Found> {
        for st in stmts {
            let found = match &st.kind {
                K::Exit { label, .. } | K::Continue { label, .. } => {
                    let exit = matches!(st.kind, K::Exit { .. });
                    let (word, n) = if exit { ("exit", 0) } else { ("continue", 1) };
                    seen[n] += 1;
                    let nth = seen[n];
                    let problem = match label {
                        None if at.in_loop => None,
                        None if exit => Some((
                            "EXIT cannot be used outside a loop, unless it has a label".into(),
                            false,
                        )),
                        None => Some(("CONTINUE cannot be used outside a loop".into(), false)),
                        Some(l) => {
                            let l = l.to_ascii_lowercase();
                            match at.labels.iter().rev().find(|(n, _)| *n == l) {
                                None => Some((
                                    alloc::format!(
                                        "there is no label \"{l}\" attached to any block or loop enclosing this statement"
                                    ),
                                    true,
                                )),
                                Some((_, false)) if !exit => Some((
                                    alloc::format!(
                                        "block label \"{l}\" cannot be used in CONTINUE"
                                    ),
                                    true,
                                )),
                                _ => None,
                            }
                        }
                    };
                    problem.map(|(msg, at_label)| (msg, word, nth, at_label))
                }
                K::Block(b) => labeled(b, at, seen),
                K::If {
                    branches,
                    else_branch,
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, at, seen))
                    .or_else(|| walk(else_branch, at, seen)),
                K::Case {
                    branches,
                    else_branch,
                    ..
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, at, seen))
                    .or_else(|| walk(else_branch.as_deref()?, at, seen)),
                K::While { body, label, .. }
                | K::Loop { body, label }
                | K::ForEach { body, label, .. }
                | K::ForRange { body, label, .. }
                | K::ForQuery { body, label, .. }
                | K::ForCursor { body, label, .. }
                | K::ForExecute { body, label, .. } => {
                    let was = core::mem::replace(&mut at.in_loop, true);
                    let mark = at.labels.len();
                    at.labels
                        .extend(label.as_ref().map(|l| (l.to_ascii_lowercase(), true)));
                    let found = walk(body, at, seen);
                    at.labels.truncate(mark);
                    at.in_loop = was;
                    found
                }
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    fn labeled(b: &PlPgSqlBlock, at: &mut Around, seen: &mut [usize; 2]) -> Option<Found> {
        let mark = at.labels.len();
        at.labels
            .extend(b.label.as_ref().map(|l| (l.to_ascii_lowercase(), false)));
        let found = walk(&b.statements, at, seen).or_else(|| {
            b.exception_handlers
                .iter()
                .find_map(|h| walk(&h.body, at, seen))
        });
        at.labels.truncate(mark);
        found
    }
    let mut at = Around {
        in_loop: false,
        labels: Vec::new(),
    };
    let Some((message, word, nth, at_label)) = labeled(block, &mut at, &mut [0, 0]) else {
        return Ok(());
    };
    // the nth EXIT (or CONTINUE) of the text, or the label after it
    let pos = crate::lexer::tokenize_with_offsets(src, crate::lexer::Dialect::PG)
        .ok()
        .and_then(|(t, o)| {
            let k = (0..t.len())
                .filter(|&k| matches!(&t[k], Token::Ident(w) if w.eq_ignore_ascii_case(word)))
                .nth(nth - 1)?;
            o.get(if at_label { k + 1 } else { k }).copied()
        });
    Err(ParseError {
        message,
        token_pos: 0,
        body_pos: pos.and_then(|b| u32::try_from(b).ok()),
    })
}
