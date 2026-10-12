//! The line an error's CONTEXT starts with when it came from a statement's
//! SQL or expression, as PostgreSQL 18.6 writes it: `SQL statement "…"`,
//! `PL/pgSQL assignment "…"`, `PL/pgSQL expression "…"`.

use alloc::string::String;

use spg_sql::ast::{PlPgSqlStmt, PlPgSqlStmtKind, ReturnTarget};

/// `text` without its first word (`RETURN 1/0` is `1/0`), when it starts
/// with `word`.
fn after_word<'t>(text: &'t str, word: &str) -> Option<&'t str> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// `SELECT 1/0 INTO x, y` without its INTO clause, as PG quotes it.
fn without_into(text: &str, vars: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(at) = lower.find(" into ") else {
        return String::from(text);
    };
    let mut end = at + " into ".len();
    for v in vars.split(',') {
        let rest = &lower[end..];
        let skipped = rest.len() - rest.trim_start_matches([' ', ',', '\n', '\t']).len();
        end += skipped;
        if lower[end..].starts_with(&v.trim().to_ascii_lowercase()) {
            end += v.trim().len();
        }
    }
    let mut out = String::from(text[..at].trim_end());
    out.push_str(&text[end..]);
    out
}

/// What a CONTEXT says of `stmt`, if anything, and the kind its own line
/// names (`PERFORM` for a PERFORM).
pub(super) fn describe(stmt: &PlPgSqlStmt, kind: &'static str) -> (Option<String>, &'static str) {
    let Some(text) = stmt.text.as_deref() else {
        return (None, kind);
    };
    let quote = |what: &str, t: &str| Some(alloc::format!("{what} \"{t}\""));
    match &stmt.kind {
        PlPgSqlStmtKind::EmbeddedSql(_) => match after_word(text, "perform") {
            Some(rest) => (
                quote("SQL statement", &alloc::format!("SELECT {rest}")),
                "PERFORM",
            ),
            None => (quote("SQL statement", text), kind),
        },
        PlPgSqlStmtKind::SelectInto { var, .. } => {
            (quote("SQL statement", &without_into(text, var)), kind)
        }
        PlPgSqlStmtKind::Assign { .. } => (quote("PL/pgSQL assignment", text), kind),
        PlPgSqlStmtKind::Return(ReturnTarget::Expr(_)) => (
            after_word(text, "return").and_then(|e| quote("PL/pgSQL expression", e)),
            kind,
        ),
        _ => (None, kind),
    }
}
