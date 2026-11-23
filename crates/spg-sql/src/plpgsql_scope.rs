//! What PostgreSQL 18.6 refuses when it compiles a PL/pgSQL body: an
//! assignment to a variable no scope around it declares, and an EXIT or
//! CONTINUE no loop or label around it answers.

use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::Token;
use crate::parser::ParseError;

/// How a statement assigns a variable, which decides PG's message for an
/// unknown one and where its name stands in the text.
#[derive(Clone, Copy, PartialEq)]
enum Via {
    Assign,
    ForEach,
    /// one of a FOREACH's list of variables
    ForEachList,
    Diagnostics,
    /// a FOR loop's over rows, alone or one of a list
    ForRow,
    ForRowList,
}

/// A label in scope, and `label.x` for each name its scope declares.
fn labelled(scope: &mut Vec<(String, bool)>, label: Option<&str>, names: &[(String, bool)]) {
    let Some(l) = label.map(str::to_ascii_lowercase) else {
        return;
    };
    scope.extend(names.iter().map(|(n, c)| (alloc::format!("{l}.{n}"), *c)));
    scope.push((alloc::format!("\0label {l}"), false));
}

/// The first assignment (`x := …`, `SELECT … INTO x`, `FOREACH x`) to a
/// name no scope around it declares, as PostgreSQL 18.6 refuses it,
/// pointing at that assignment of it.
fn unknown_variable(
    block: &crate::ast::PlPgSqlBlock,
    src: &str,
    params: &[String],
) -> Result<(), ParseError> {
    use crate::ast::{AssignTarget, PlPgSqlStmt, PlPgSqlStmtKind as K};
    fn walk(
        stmts: &[PlPgSqlStmt],
        scope: &mut Vec<(String, bool)>,
        seen: &mut Vec<(String, Via)>,
    ) -> Option<(String, usize, Via, bool)> {
        for st in stmts {
            // each name the statement assigns, and how
            let mut targets: Vec<(String, Via)> = Vec::new();
            match &st.kind {
                K::Assign {
                    target: AssignTarget::Local(n),
                    ..
                } => targets.push((n.clone(), Via::Assign)),
                K::SelectInto { var, .. }
                | K::DmlInto { var, .. }
                | K::ExecuteDynamic {
                    into: Some(var), ..
                } => targets.extend(var.split(',').map(|v| (v.into(), Via::Assign))),
                K::ForQuery { var, .. } | K::ForExecute { var, .. } => {
                    let via = if var.contains(',') {
                        Via::ForRowList
                    } else {
                        Via::ForRow
                    };
                    targets.extend(var.split(',').map(|v| (v.into(), via)));
                }
                K::ForEach { var, .. } if var.contains(',') => {
                    targets.extend(var.split(',').map(|v| (v.into(), Via::ForEachList)))
                }
                K::ForEach { var, .. } => targets.push((var.clone(), Via::ForEach)),
                K::GetDiagnostics { items, .. } => {
                    targets.extend(items.iter().map(|(v, _)| (v.clone(), Via::Diagnostics)))
                }
                _ => {}
            }
            for (t, via) in targets {
                // `rec.f` is known when `rec` is; `label.x` when that scope
                // declares `x`
                let full = t.trim().to_ascii_lowercase();
                let name = String::from(full.split('.').next().unwrap_or(""));
                seen.push((name.clone(), via));
                let is_label = |v: &(String, bool)| v.0 == alloc::format!("\0label {name}");
                let known = if full.contains('.') && scope.iter().any(is_label) {
                    &full
                } else {
                    &name
                };
                // the innermost declaration of the name decides
                let declared = scope.iter().rev().find(|v| v.0 == *known).map(|v| v.1);
                let constant = declared == Some(true);
                if !name.starts_with('$') && declared.is_none() || constant {
                    let nth = seen.iter().filter(|n| n.0 == name && n.1 == via).count();
                    return Some((full, nth, via, constant));
                }
            }
            let mark = scope.len();
            let found = match &st.kind {
                K::Block(b) => block_scope(b, scope, seen),
                K::If {
                    branches,
                    else_branch,
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, scope, seen))
                    .or_else(|| walk(else_branch, scope, seen)),
                K::Case {
                    branches,
                    else_branch,
                    ..
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, scope, seen))
                    .or_else(|| walk(else_branch.as_deref()?, scope, seen)),
                K::ForQuery { body, label, .. } | K::ForExecute { body, label, .. } => {
                    labelled(scope, label.as_deref(), &[]);
                    walk(body, scope, seen)
                }
                K::While { body, label, .. }
                | K::Loop { body, label }
                | K::ForEach { body, label, .. } => {
                    labelled(scope, label.as_deref(), &[]);
                    walk(body, scope, seen)
                }
                K::ForRange {
                    var, body, label, ..
                }
                | K::ForCursor {
                    var, body, label, ..
                } => {
                    scope.push((var.to_ascii_lowercase(), false));
                    labelled(
                        scope,
                        label.as_deref(),
                        &[(var.to_ascii_lowercase(), false)],
                    );
                    walk(body, scope, seen)
                }
                _ => None,
            };
            scope.truncate(mark);
            if found.is_some() {
                return found;
            }
        }
        None
    }
    fn block_scope(
        b: &crate::ast::PlPgSqlBlock,
        scope: &mut Vec<(String, bool)>,
        seen: &mut Vec<(String, Via)>,
    ) -> Option<(String, usize, Via, bool)> {
        // the caller takes them back when the block's statement ends
        let names: Vec<(String, bool)> = b
            .declarations
            .iter()
            .map(|d| (d.name.to_ascii_lowercase(), d.constant))
            .collect();
        scope.extend(names.iter().cloned());
        labelled(scope, b.label.as_deref(), &names);
        walk(&b.statements, scope, seen).or_else(|| {
            // a handler reads SQLSTATE and SQLERRM, which it may not assign
            b.exception_handlers.iter().find_map(|h| {
                let mark = scope.len();
                scope.extend([("sqlstate".into(), true), ("sqlerrm".into(), true)]);
                let found = walk(&h.body, scope, seen);
                scope.truncate(mark);
                found
            })
        })
    }
    let mut scope: Vec<(String, bool)> = params
        .iter()
        .map(|p| (p.to_ascii_lowercase(), false))
        .collect();
    scope.push((String::from("found"), false));
    let Some((full, nth, via, constant)) = block_scope(block, &mut scope, &mut Vec::new()) else {
        return Ok(());
    };
    let name = full.split('.').next().unwrap_or("");
    // the nth time the body's text assigns to that name
    let at = crate::lexer::tokenize_with_offsets(src, crate::lexer::Dialect::PG)
        .ok()
        .and_then(|(t, o)| {
            let named = |k: usize| matches!(&t[k], Token::Ident(w) if w.eq_ignore_ascii_case(name));
            let after = |k: usize, w: &str| {
                k > 0 && matches!(&t[k - 1], Token::Ident(x) if x.eq_ignore_ascii_case(w))
            };
            let assigned = |k: usize| match via {
                Via::ForEach => after(k, "foreach"),
                Via::ForRow => k > 0 && matches!(&t[k - 1], Token::For),
                Via::ForRowList => {
                    k > 0
                        && matches!(&t[k - 1], Token::For | Token::Comma)
                        && matches!(t.get(k + 1), Some(Token::Comma | Token::In | Token::Dot))
                }
                Via::ForEachList => {
                    (after(k, "foreach") || k > 0 && matches!(&t[k - 1], Token::Comma))
                        && matches!(t.get(k + 1), Some(Token::Comma | Token::In))
                }
                Via::Diagnostics => {
                    (after(k, "diagnostics") || k > 0 && matches!(&t[k - 1], Token::Comma))
                        && matches!(t.get(k + 1), Some(Token::Eq | Token::ColonEq))
                }
                Via::Assign => {
                    matches!(t.get(k + 1), Some(Token::ColonEq | Token::Dot))
                        || k > 0 && matches!(&t[k - 1], Token::Into)
                }
            };
            (0..t.len())
                .filter(|&k| named(k) && assigned(k))
                .nth(nth - 1)
                .map(|k| o[k])
        });
    Err(ParseError {
        message: if constant {
            alloc::format!("variable \"{name}\" is declared CONSTANT")
        } else if via == Via::ForEach {
            "loop variable of FOREACH must be a known variable or list of variables".into()
        } else if via == Via::ForRow {
            "loop variable of loop over rows must be a record variable or list of scalar variables"
                .into()
        } else {
            alloc::format!("\"{full}\" is not a known variable")
        },
        token_pos: 0,
        body_pos: at.and_then(|b| u32::try_from(b).ok()),
    })
}

/// Check a PL/pgSQL body as PostgreSQL compiles it, before any of it runs.
pub fn check_body(
    block: &crate::ast::PlPgSqlBlock,
    src: &str,
    params: &[String],
) -> Result<(), ParseError> {
    crate::plpgsql_jumps::misplaced_jump(block, src)?;
    unknown_variable(block, src, params)
}
