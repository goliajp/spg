//! Clauses PostgreSQL analyses apart from the statement's text, so their
//! errors carry no position: an ALTER TABLE's DEFAULT, CHECK and
//! generation expressions, a CREATE DOMAIN's CHECK, and all of a CREATE
//! POLICY (18.6). A column's type and collation in an ALTER TABLE, a
//! CREATE DOMAIN's DEFAULT and an ALTER COLUMN's USING keep theirs.

use spg_sql::lexer::{self, Dialect, Token};

/// Whether the error PostgreSQL would place at `at` (1-based) in `sql`
/// is one it reports with no position.
pub(in crate::pgwire) fn unlocated(sql: &str, at: usize) -> bool {
    let Ok((tokens, offsets)) = lexer::tokenize_with_offsets(sql, Dialect::PG) else {
        return false;
    };
    let lead = |i: usize| tokens.get(i).map(word).unwrap_or_default();
    let alter = match (lead(0).as_str(), lead(1).as_str()) {
        ("create", "policy") => return true,
        ("alter", "table") => true,
        ("create", "domain") => false,
        _ => return false,
    };
    offsets
        .iter()
        .position(|&o| sql[..o].chars().count() + 1 == at)
        .is_some_and(|i| in_an_expression(&tokens, i, alter))
}

fn word(t: &Token) -> String {
    match t {
        Token::Ident(s) => s.to_ascii_lowercase(),
        other => format!("{other:?}").to_ascii_lowercase(),
    }
}

/// Whether token `i` sits in a CHECK's parentheses, or, in an ALTER
/// TABLE, in a generation expression or after a DEFAULT, up to the next
/// constraint of the column or the next subcommand.
fn in_an_expression(tokens: &[Token], i: usize, alter: bool) -> bool {
    let ends = [
        "collate",
        "not",
        "null",
        "constraint",
        "primary",
        "unique",
        "references",
        "using",
        "type",
        "add",
    ];
    // how many parentheses enclose token i
    let mut level = tokens[..i].iter().fold(0isize, |d, t| match t {
        Token::LParen => d + 1,
        Token::RParen => d - 1,
        _ => d,
    });
    if level == 0 && ends.contains(&word(&tokens[i]).as_str()) {
        return false;
    }
    let mut depth = 0usize;
    for j in (0..i).rev() {
        match &tokens[j] {
            Token::RParen => depth += 1,
            Token::LParen if depth > 0 => depth -= 1,
            Token::LParen => {
                let before = j.checked_sub(1).map(|k| word(&tokens[k]));
                if before.as_deref() == Some("check") || (alter && before.as_deref() == Some("as"))
                {
                    return true;
                }
                level -= 1;
            }
            _ if depth > 0 || level > 0 => {}
            Token::Comma => return false,
            t if alter && matches!(t, Token::Default) => return true,
            t if ends.contains(&word(t).as_str()) => return false,
            _ => {}
        }
    }
    false
}
