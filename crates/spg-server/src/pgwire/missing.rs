//! Where PostgreSQL draws its caret for something that does not exist:
//! where a query refers to the thing (a table in FROM, a column, a name in
//! a string such as `'t'::regclass`), not where a utility statement names
//! its target (`DROP TABLE t`); a type where a column, cast or argument
//! uses it, a schema where something is created in it (18.6).

use spg_engine::EngineError;
use spg_sql::lexer::{self, Dialect, Token};
use spg_sql::parser::{identifier_position, string_literal_position};

pub(crate) fn parse_error_position(e: &EngineError, sql: &str) -> Option<usize> {
    located_position(e, sql).map(|at| super::position::widen(e, sql, at))
}

/// [`parse_error_position`] at the token itself, before an element PostgreSQL
/// reports at its enclosing list is moved there.
pub(crate) fn located_position(e: &EngineError, sql: &str) -> Option<usize> {
    if matches!(e, EngineError::Unlocated { .. }) {
        return None;
    }
    // one raised with its own code, or inside a called routine: see raised_position
    use spg_engine::{EngineError as E, eval::EvalError as V};
    if let E::Raised { .. } | E::Eval(V::InContext { .. } | V::Raised { .. }) = e {
        return super::position::raised_position(e, sql);
    }
    // the raw parser reads those clauses with the statement: a syntax error keeps its
    // position, while a name the parser looks up (a collation) is analysis's
    // a sequence's type is checked as the statement runs, not where it is written
    // and a FROM name given twice at one level is refused with no position
    if matches!(e, E::Parse(p) if p.message == "sequence type must be smallint, integer, or bigint"
        || spg_engine::is_duplicate_name_refusal(&p.message))
    {
        return None;
    }
    let parsed = matches!(e, E::Parse(p) if !p.message.starts_with("collation \""));
    statement_position(e, sql).filter(|&at| parsed || !super::position::unlocated(sql, at))
}

fn statement_position(e: &EngineError, sql: &str) -> Option<usize> {
    let wire = super::engine_error_to_wire(e).1;
    let msg = crate::strip_internal_error_prefixes(&wire);
    // the text's encoding is checked whole, with no place to point at
    if msg.starts_with("invalid byte sequence for encoding") {
        return None;
    }
    let found = super::position::raw_error_position(e, sql).or_else(|| {
        if msg != "no schema has been selected to create in" {
            return None;
        }
        let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
        let target = created_table_at(&tokens)?;
        Some(sql[..offsets[target]].chars().count() + 1)
    });
    // a token the engine carried is where it was raised; a name read back out
    // of the message can land on the wrong statement part
    let carried = matches!(e, EngineError::Parse(_) | EngineError::Located { .. })
        || e.error_token().is_some();
    if carried || !msg.contains("does not exist") {
        return found;
    }
    // a database or a role PostgreSQL does not find is pointed at nowhere,
    // and a type named only in a string argument (`has_type_privilege`)
    let in_a_string_only =
        |name: &str| identifier_position(sql, Dialect::PG, name.trim_end_matches("[]")).is_none();
    let cast_to_regrole = msg.split('"').nth(1).is_some_and(|name| {
        let spelled = format!("'{name}'::regrole");
        sql.to_ascii_lowercase()
            .contains(&spelled.to_ascii_lowercase())
    });
    // a table's constraint is looked up apart from the text (ON CONSTRAINT)
    if msg.starts_with("database ")
        || msg.starts_with("text search parser ")
        || (msg.starts_with("constraint \"") && msg.contains("\" for table \""))
        || (msg.starts_with("role ") && !cast_to_regrole)
        || (found.is_none()
            && msg.starts_with("type ")
            && msg.split('"').nth(1).is_some_and(in_a_string_only))
    {
        return None;
    }
    let found = found.or_else(|| {
        // quoted, or bare as in `type notype does not exist`
        let name = msg
            .split('"')
            .nth(1)
            .or_else(|| msg.split_whitespace().nth(1))?;
        identifier_position(sql, Dialect::PG, name)
            .or_else(|| string_literal_position(sql, Dialect::PG, name))
            .or_else(|| identifier_position(sql, Dialect::PG, name.split_once('.')?.0))
            // an array type, `nosuch[]`, at its element's name
            .or_else(|| identifier_position(sql, Dialect::PG, name.split_once('[')?.0))
    })?;
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
    let word = |t: &Token| match t {
        Token::Ident(s) => s.to_ascii_lowercase(),
        other => format!("{other:?}").to_ascii_lowercase(),
    };
    let mut words = tokens
        .iter()
        .filter(|t| !matches!(t, Token::LParen))
        .map(word);
    let first = words.next().unwrap_or_default();
    let second = words.next().unwrap_or_default();
    let query = [
        "select", "insert", "update", "delete", "with", "values", "table", "explain", "merge",
        "call",
    ];
    if query.contains(&first.as_str()) {
        return Some(found);
    }
    // a column's, an argument's or an attribute's type, not one acted on or a cast's
    let at = offsets
        .iter()
        .position(|&o| sql[..o].chars().count() + 1 == found);
    if msg.starts_with("type ") {
        // a routine's return type is not pointed at
        let returned = super::field_position::follows_word(&tokens, at, "returns");
        let attribute = super::field_position::attribute_type(&tokens, at);
        let used = first == "declare"
            || (first == "create" && !matches!(second.as_str(), "type" | "cast"))
            || (first == "alter" && (second == "table" || (second == "type" && attribute)));
        return (used && !returned).then_some(found);
    }
    if msg.starts_with("schema ") {
        // the created table, or a column type's qualifier
        let qualifier = at.is_some_and(|i| {
            matches!(tokens.get(i + 1), Some(Token::Dot)) && tokens[..i].contains(&Token::LParen)
        });
        // in an ALTER TABLE, the qualifier of the type a column is added or altered to
        let column_type = at.is_some_and(|i| {
            matches!(tokens.get(i + 1), Some(Token::Dot))
                && i >= 2
                && (word(&tokens[i - 1]) == "type"
                    || matches!(word(&tokens[i - 2]).as_str(), "add" | "column"))
        });
        let altered = first == "alter" && second == "table" && column_type;
        return (altered
            || (first == "create"
                && ((at.is_some() && created_table_at(&tokens) == at) || qualifier)))
            .then_some(found);
    }
    // an ALTER TABLE's column collation, at its COLLATE
    if msg.starts_with("collation ") && first == "alter" && second == "table" {
        return Some(found);
    }
    // CREATE TABLE and CREATE INDEX point at a name an expression of theirs
    // uses: a CHECK, a DEFAULT, a generated column, an index key, a LIKE source
    let creates = ["table", "index", "unique", "temp", "temporary", "unlogged"];
    if first == "create" && creates.contains(&second.as_str()) {
        let at = at?;
        // a key's missing column is pointed at its UNIQUE / PRIMARY KEY
        if msg.contains("named in key") {
            let open = (0..at)
                .rev()
                .find(|&j| matches!(tokens[j], Token::LParen))?;
            let lead = if word(&tokens[open - 1]) == "key" {
                open - 2
            } else {
                open - 1
            };
            return Some(sql[..*offsets.get(lead)?].chars().count() + 1);
        }
        if msg.contains("named in partition key") || in_an_expression(&tokens, at, &word) {
            return Some(found);
        }
    }
    // a utility statement's own target has none; a query inside it does (`CREATE VIEW v AS
    // SELECT`, `COPY (SELECT`, a cursor's after its FOR), not a privilege's name
    let declared = |i: usize| first == "declare" && matches!(&tokens[i - 1], Token::For);
    let select = |i: usize| {
        matches!(tokens[i], Token::Select) && matches!(&tokens[i - 1], Token::As | Token::LParen)
    };
    let query_starts = (1..tokens.len()).find(|&i| declared(i) || select(i));
    let query_starts = query_starts.and_then(|i| Some(sql[..*offsets.get(i)?].chars().count() + 1));
    query_starts.is_some_and(|at| found >= at).then_some(found)
}

/// Whether token `at` sits in an expression of a CREATE TABLE or CREATE
/// INDEX, rather than naming a column of a list or a table the statement
/// acts on: the parenthesis around it follows `CHECK`, `AS`, a call's
/// name or another parenthesis, or a `DEFAULT`, `WHERE` or `LIKE` leads.
fn in_an_expression(tokens: &[Token], at: usize, word: &dyn Fn(&Token) -> String) -> bool {
    // a call, schema-qualified too, wherever it stands, not a table named
    let after = tokens.get(at + 1);
    let qualified_call =
        matches!(after, Some(Token::Dot)) && matches!(tokens.get(at + 3), Some(Token::LParen));
    let before = at.checked_sub(1).map(|i| word(&tokens[i]));
    let table = |w: &str| matches!(w, "references" | "on" | "table" | "exists" | "dot");
    if (matches!(after, Some(Token::LParen)) || qualified_call)
        && !before.as_deref().is_some_and(table)
    {
        return true;
    }
    let mut depth = 0usize;
    for j in (0..at).rev() {
        match &tokens[j] {
            Token::RParen => depth += 1,
            Token::LParen if depth > 0 => depth -= 1,
            Token::LParen => {
                let Some(before) = j.checked_sub(1).map(|i| &tokens[i]) else {
                    return false;
                };
                let named = |w: &str| word(before) == w;
                if named("check") || named("as") || matches!(before, Token::LParen) {
                    return true;
                }
                if named("inherits") {
                    return false;
                }
                // a call's name, not the table or a REFERENCES target
                let lead = j.checked_sub(2).map(|i| word(&tokens[i]));
                return matches!(before, Token::Ident(_)) && !lead.as_deref().is_some_and(table);
            }
            t if depth == 0 && matches!(word(t).as_str(), "default" | "where" | "like") => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Where the name of the table `CREATE [TEMP | UNLOGGED] TABLE name (…)`
/// makes starts, as a token index: the only schema lookup PostgreSQL
/// draws a caret for (not `AS SELECT`, not a `REFERENCES` target).
fn created_table_at(tokens: &[Token]) -> Option<usize> {
    if tokens.first() != Some(&Token::Create) {
        return None;
    }
    let table = tokens
        .iter()
        .take(4)
        .position(|t| matches!(t, Token::Table))?;
    let word = |i: usize, w: &str| matches!(tokens.get(i), Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w));
    let ctas = (1..tokens.len()).any(|i| {
        matches!(tokens[i - 1], Token::As)
            && (matches!(tokens[i], Token::Select | Token::Values) || word(i, "with"))
    });
    let mut name = table + 1;
    if word(name, "if") {
        name += 3;
    }
    (!ctas && name < tokens.len()).then_some(name)
}

/// `COPY (<query>) TO STDOUT` runs its query alone; the caret is the client's statement's.
pub(crate) fn position_in_copy(e: &EngineError, source: &super::CopyToSource<'_>) -> Option<usize> {
    let super::CopyToSource::Query(query, whole) = source else {
        return None;
    };
    let before = whole[..whole.find(query)?].chars().count();
    parse_error_position(e, query).map(|p| p + before)
}

/// Where the last ORDER BY names position `n`: a top-level key that is
/// that integer alone, which is where PostgreSQL's caret sits.
pub(crate) fn order_position(sql: &str, n: i64) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
    let is_by = |t: &Token| {
        matches!(t, Token::By) || matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("by"))
    };
    let by = (1..tokens.len())
        .rev()
        .find(|&i| is_by(&tokens[i]) && tokens[i - 1] == Token::Order)?;
    let mut depth = 0i32;
    let key = (by + 1..tokens.len()).find(|&i| {
        match tokens[i] {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            _ => {}
        }
        depth == 0
            && tokens[i] == Token::Integer(n)
            && (is_by(&tokens[i - 1]) || tokens[i - 1] == Token::Comma)
    })?;
    Some(sql[..*offsets.get(key)?].chars().count() + 1)
}

/// Where a dollar-quoted body's first `RETURN <value>` has its value: the
/// caret PostgreSQL draws for a void function's RETURN.
pub(crate) fn void_return_position(sql: &str) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
    tokens.iter().enumerate().find_map(|(i, t)| {
        let Token::String(body) = t else {
            return None;
        };
        if !sql.get(*offsets.get(i)?..)?.starts_with('$') {
            return None;
        }
        let (inner, at) = lexer::tokenize_with_offsets(body, Dialect::PG).ok()?;
        let is_return =
            |t: &Token| matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("return"));
        let value =
            (1..inner.len()).find(|&k| is_return(&inner[k - 1]) && inner[k] != Token::Semicolon)?;
        plpgsql_body_position(sql, i, *at.get(value)?)
    })
}

/// The 1-based character position of `body_off`, a byte offset into the
/// text of the PL/pgSQL body that is the dollar-quoted token `body_token`.
pub(super) fn plpgsql_body_position(
    sql: &str,
    body_token: usize,
    body_off: usize,
) -> Option<usize> {
    let (_, offsets) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).ok()?;
    // the body token, or the statement's first dollar-quoted one when the
    // error could not say which (CREATE FUNCTION's check of its body)
    let quoted = |o: &usize| {
        let r = sql.get(*o..).unwrap_or("");
        r.starts_with("$$")
            || r.get(1..)
                .is_some_and(|t| t.starts_with(char::is_alphabetic))
                && r.starts_with('$')
    };
    let given = offsets.get(body_token).copied().filter(quoted);
    let Some(tag_start) = given.or_else(|| offsets.iter().copied().find(quoted)) else {
        return quoted_body_position(sql, body_off);
    };
    let rest = sql.get(tag_start..)?;
    // `$$` or `$tag$`: the text begins after the second `$`.
    let tag_len = rest.get(1..)?.find('$')? + 2;
    let byte = tag_start + tag_len + body_off;
    if byte > sql.len() || !sql.is_char_boundary(byte) {
        return None;
    }
    Some(sql[..byte].chars().count() + 1)
}

/// [`plpgsql_body_position`] for a body written `AS '…'`, where each `'`
/// of the body is written twice.
fn quoted_body_position(sql: &str, body_off: usize) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
    let at = tokens
        .windows(2)
        .position(|w| matches!(w, [Token::As, Token::String(_)]))?;
    let start = *offsets.get(at + 1)? + 1;
    let raw = sql.get(start..)?;
    let (mut byte, mut read) = (start, 0);
    let mut chars = raw.chars().peekable();
    while read < body_off {
        let c = chars.next()?;
        byte += c.len_utf8();
        read += c.len_utf8();
        if c == '\'' && chars.peek() == Some(&'\'') {
            chars.next();
            byte += 1;
        }
    }
    Some(sql[..byte].chars().count() + 1)
}
