//! The line an error's CONTEXT starts with when it came from a statement's
//! SQL or expression, as PostgreSQL 18.6 writes it: `SQL statement "…"`,
//! `PL/pgSQL assignment "…"`, `PL/pgSQL expression "…"`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, PlPgSqlStmt, PlPgSqlStmtKind, ReturnTarget};

/// `text` without its first word (`RETURN 1/0` is `1/0`), when it starts
/// with `word`.
fn after_word<'t>(text: &'t str, word: &str) -> Option<&'t str> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// Where `INTO [STRICT] x, y` sits in `text`: the space before it, and
/// its end. A DML statement's is the one after its RETURNING.
fn into_span(text: &str, vars: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let from = lower.find(" returning ").unwrap_or(0);
    let at = from + lower[from..].find(" into ")?;
    let mut end = at + " into ".len();
    if lower[end..].starts_with("strict ") {
        end += "strict ".len();
    }
    for v in vars.split(',') {
        let rest = &lower[end..];
        let skipped = rest.len() - rest.trim_start_matches([' ', ',', '\n', '\t']).len();
        end += skipped;
        if lower[end..].starts_with(&v.trim().to_ascii_lowercase()) {
            end += v.trim().len();
        }
    }
    Some((at, end))
}

/// `SELECT 1/0 INTO x, y` without its INTO clause, as PG quotes it.
fn without_into(text: &str, vars: &str) -> String {
    let Some((at, end)) = into_span(text, vars) else {
        return String::from(text);
    };
    let mut out = String::from(text[..at].trim_end());
    out.push_str(&text[end..]);
    out
}

/// The same with the clause blanked, as PG parses it: positions in the
/// rest stay where they were written, and none trail the statement.
fn blank_into(text: &str, vars: &str) -> String {
    let Some((at, end)) = into_span(text, vars) else {
        return String::from(text);
    };
    let blank = " ".repeat(text[at + 1..end].chars().count());
    let out = alloc::format!("{}{blank}{}", &text[..=at], &text[end..]);
    String::from(out.trim_end())
}

/// `text` from just past `head` up to the first top-level `tail` (both
/// words, matched without regard to case), trimmed.
fn between<'t>(text: &'t str, head: &str, tail: &str) -> Option<&'t str> {
    let rest = after_word(text, head)?;
    let lower = rest.to_ascii_lowercase();
    let end = lower.find(&alloc::format!(" {tail}"))?;
    Some(rest[..end].trim())
}

/// The arguments after a RAISE's format string, split at top-level commas.
fn raise_args(text: &str) -> Vec<&str> {
    let Some(open) = text.find('\'') else {
        return Vec::new();
    };
    let mut quoted = true;
    let (mut depth, mut start, mut out) = (0usize, None, Vec::new());
    for (i, ch) in text.char_indices().skip_while(|(i, _)| *i <= open) {
        match ch {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            ',' if !quoted && depth == 0 => {
                if let Some(s) = start {
                    out.push(text[s..i].trim());
                }
                start = Some(i + 1);
            }
            _ => {}
        }
        if !quoted
            && depth == 0
            && text[i..].len() >= 6
            && text[i..i + 6].eq_ignore_ascii_case(" using")
        {
            break;
        }
    }
    if let Some(s) = start {
        let end = text
            .to_ascii_lowercase()
            .find(" using ")
            .filter(|e| *e > s)
            .unwrap_or(text.len());
        out.push(text[s..end].trim().trim_end_matches(';'));
    }
    out
}

/// Whether evaluating `e` fails while PostgreSQL plans it: a subexpression
/// that reads no variable folds to a constant then, and its error is
/// raised with the expression quoted. One that fails only when it runs is
/// not. A literal that does not read as its type fails at parse instead,
/// which PG reports another way.
fn fails_when_planned(e: &Expr) -> bool {
    // one with a subquery runs as a query, quoted whenever it fails
    if crate::subquery::expr_has_subquery(e) {
        return true;
    }
    let mut probe = e.clone();
    let mut failed = false;
    crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
        if failed || matches!(n, Expr::Literal(_)) || !crate::eval::compiled::constant_expr(n) {
            return failed;
        }
        let ctx = crate::eval::EvalContext::new(&[], None);
        let row = spg_storage::Row::new(Vec::new());
        if let Err(err) = crate::eval::eval_expr(n, &row, &ctx) {
            failed = crate::sqlstate::error_to_wire(&crate::EngineError::Eval(err)).0 != "22P02";
        }
        true
    });
    failed
}

/// What a CONTEXT says of a declaration's initial value that fails.
pub(super) fn declaration(d: &spg_sql::ast::PlPgSqlDeclare) -> Option<String> {
    d.default.as_ref().filter(|e| fails_when_planned(e))?;
    Some(alloc::format!(
        "PL/pgSQL expression \"{}\"",
        d.default_text.as_deref()?
    ))
}

/// What a CONTEXT says of `stmt`, if anything, and the kind its own line
/// names (`PERFORM` for a PERFORM).
pub(super) fn describe(stmt: &PlPgSqlStmt, kind: &'static str) -> (Option<String>, &'static str) {
    let Some(text) = stmt.text.as_deref() else {
        return (None, kind);
    };
    let quote = |what: &str, t: &str| Some(alloc::format!("{what} \"{t}\""));
    use spg_sql::ast::Statement as S;
    match &stmt.kind {
        // a transaction command is the body's own statement, or refused as one: no SQL it runs
        PlPgSqlStmtKind::EmbeddedSql(s)
            if matches!(
                **s,
                S::Commit
                    | S::Rollback
                    | S::CommitAndChain
                    | S::RollbackAndChain
                    | S::Begin(_)
                    | S::Savepoint(_)
                    | S::ReleaseSavepoint(_)
            ) =>
        {
            (None, kind)
        }
        PlPgSqlStmtKind::EmbeddedSql(_) => match after_word(text, "perform") {
            Some(rest) => (
                quote("SQL statement", &alloc::format!("SELECT {rest}")),
                "PERFORM",
            ),
            None => (quote("SQL statement", text), kind),
        },
        PlPgSqlStmtKind::SelectInto { var, .. } | PlPgSqlStmtKind::DmlInto { var, .. } => {
            (quote("SQL statement", &without_into(text, var)), kind)
        }
        PlPgSqlStmtKind::ForQuery { .. } => (
            for_query(text).and_then(|q| quote("SQL statement", q)),
            kind,
        ),
        PlPgSqlStmtKind::Assign { value, .. } => {
            // a constant is converted to the variable's type while planned
            // too; one that does not read as the type is dropped later
            let constant = crate::eval::compiled::constant_expr(value);
            let planned = constant || fails_when_planned(value);
            (
                planned
                    .then(|| quote("PL/pgSQL assignment", text))
                    .flatten(),
                kind,
            )
        }
        _ => (planned_expression(stmt, text), kind),
    }
}

/// `PL/pgSQL expression "…"` for the first of `stmt`'s expressions that
/// fails when planned, when its text can be cut out of `text`.
fn planned_expression(stmt: &PlPgSqlStmt, text: &str) -> Option<String> {
    let (_, t) = expressions(stmt, text)
        .into_iter()
        .find(|(e, _)| fails_when_planned(e))?;
    Some(alloc::format!("PL/pgSQL expression \"{}\"", t?))
}

/// The texts PostgreSQL parses for `stmt`, as an error's QUERY field
/// quotes them: its SQL, or each of its expressions.
pub(crate) fn queries(stmt: &PlPgSqlStmt) -> Vec<String> {
    let Some(text) = stmt.text.as_deref() else {
        return Vec::new();
    };
    let sql = match &stmt.kind {
        PlPgSqlStmtKind::EmbeddedSql(_) => Some(
            after_word(text, "perform")
                .map_or_else(|| String::from(text), |r| alloc::format!("SELECT {r}")),
        ),
        PlPgSqlStmtKind::SelectInto { var, .. } | PlPgSqlStmtKind::DmlInto { var, .. } => {
            Some(blank_into(text, var))
        }
        PlPgSqlStmtKind::ForQuery { .. } => for_query(text).map(String::from),
        PlPgSqlStmtKind::ReturnQuery(_) => after_word(text, "return")
            .and_then(|t| after_word(t, "query"))
            .map(String::from),
        PlPgSqlStmtKind::Assign { .. } => Some(String::from(text)),
        _ => None,
    };
    match sql {
        Some(q) => alloc::vec![q],
        None => expressions(stmt, text)
            .into_iter()
            .filter_map(|(_, t)| t.map(String::from))
            .collect(),
    }
}

/// `FOR r IN <query> LOOP`'s query.
fn for_query(text: &str) -> Option<&str> {
    between(text, "for", "loop")
        .and_then(|t| t.split_once(char::is_whitespace))
        .and_then(|(_, t)| after_word(t.trim_start(), "in"))
}

/// `stmt`'s expressions, each with its text when it can be cut out of
/// `text`.
pub(super) fn expressions<'s>(
    stmt: &'s PlPgSqlStmt,
    text: &'s str,
) -> Vec<(&'s Expr, Option<&'s str>)> {
    match &stmt.kind {
        PlPgSqlStmtKind::Return(ReturnTarget::Expr(e)) => {
            alloc::vec![(
                e,
                after_word(text, "return").map(|t| t.trim_end_matches(';'))
            )]
        }
        PlPgSqlStmtKind::ReturnNext(e) => {
            let rest = after_word(text, "return").and_then(|t| after_word(t, "next"));
            alloc::vec![(e, rest.map(|t| t.trim_end_matches(';')))]
        }
        PlPgSqlStmtKind::If { branches, .. } => branches
            .first()
            .map(|(c, _)| (c, between(text, "if", "then")))
            .into_iter()
            .collect(),
        PlPgSqlStmtKind::While { condition, .. } => {
            alloc::vec![(condition, between(text, "while", "loop"))]
        }
        PlPgSqlStmtKind::Case {
            selector: Some(e), ..
        } => {
            alloc::vec![(e, between(text, "case", "when"))]
        }
        PlPgSqlStmtKind::Assert { condition, .. } => {
            let cond = after_word(text, "assert").map(|t| t.split(',').next().unwrap_or(t));
            alloc::vec![(condition, cond.map(|t| t.trim().trim_end_matches(';')))]
        }
        PlPgSqlStmtKind::Raise { args, .. } => {
            let texts = raise_args(text);
            args.iter()
                .enumerate()
                .map(|(i, a)| (a, texts.get(i).copied()))
                .collect()
        }
        PlPgSqlStmtKind::ForRange { start, end, .. } => {
            let range = between(text, "for", "loop").and_then(|t| {
                t.to_ascii_lowercase()
                    .find(" in ")
                    .map(|at| t[at + 4..].trim())
            });
            let (lo, hi) = range.and_then(|r| r.split_once("..")).unzip();
            alloc::vec![(start, lo.map(str::trim)), (end, hi.map(str::trim))]
        }
        _ => Vec::new(),
    }
}
