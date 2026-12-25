//! Refusals raised as a statement is parsed that PostgreSQL raises only when the
//! statement runs. Its Parse message analyses a query (SELECT, VALUES,
//! INSERT, UPDATE, DELETE, MERGE, EXPLAIN, CALL, DECLARE, CREATE TABLE AS,
//! CREATE MATERIALIZED VIEW) but only reads the grammar of any other
//! statement; a type modifier, a sequence's type, a collation's name, a
//! relation or a WITH query that changes rows in one of those is checked at
//! Execute (matches PG18 behavior).

use spg_sql::lexer::Token;

/// The checks a utility statement meets at Execute in PostgreSQL that the
/// parser, or the check of its names and WITH queries, makes here.
const AT_RUN: [&str; 4] = [
    "length for type ",
    "NUMERIC precision ",
    "NUMERIC scale ",
    "sequence type must be smallint, integer, or bigint",
];

fn checked_at_run(message: &str) -> bool {
    AT_RUN.iter().any(|p| message.starts_with(p))
        || (message.starts_with("collation \"")
            && message.ends_with("\" for encoding \"UTF8\" does not exist"))
        || ((message.starts_with("type \"") || message.starts_with("relation \""))
            && message.ends_with("\" does not exist"))
        || message == spg_sql::element_position::NESTED_WRITE
}

fn word(t: &Token) -> Option<&str> {
    match t {
        Token::Ident(w) => Some(w.as_str()),
        other => spg_sql::lexer::keyword_text(other),
    }
}

/// Whether PostgreSQL leaves the statement unanalysed at Parse.
fn utility(tokens: &[Token]) -> bool {
    let is =
        |t: Option<&Token>, w: &str| t.and_then(word).is_some_and(|x| x.eq_ignore_ascii_case(w));
    let analysed = [
        "select", "values", "with", "insert", "update", "delete", "merge", "explain", "call",
        "declare", "table",
    ];
    let Some(first) = tokens.first() else {
        return false;
    };
    if matches!(first, Token::LParen) || analysed.iter().any(|w| is(Some(first), w)) {
        return false;
    }
    if !is(Some(first), "create") {
        return true;
    }
    // the object CREATE makes, past its modifiers
    let object = tokens[1..].iter().find(|t| {
        ![
            "or",
            "replace",
            "global",
            "local",
            "temp",
            "temporary",
            "unlogged",
        ]
        .iter()
        .any(|w| is(Some(*t), w))
    });
    if is(object, "materialized") {
        return false;
    }
    // CREATE TABLE … AS query: an AS outside every parenthesis
    let mut depth = 0usize;
    let top_as = tokens.iter().any(|t| {
        match t {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && matches!(t, Token::As)
    });
    !(is(object, "table") && top_as)
}

/// Whether the parser's refusal `message` of `sql` waits for Execute.
pub(super) fn defers(sql: &str, message: &str) -> bool {
    checked_at_run(message) && spg_sql::lexer::tokenize(sql).is_ok_and(|tokens| utility(&tokens))
}

#[cfg(test)]
mod tests {
    use super::defers;

    #[test]
    fn a_utility_statement_meets_a_nested_write_when_it_runs() {
        use spg_sql::element_position::NESTED_WRITE;
        for sql in [
            "CREATE VIEW v AS SELECT 1",
            "CREATE RULE r AS ON INSERT TO t DO ALSO DELETE FROM u",
            "CREATE POLICY p ON t USING (true)",
            "ALTER POLICY p ON t USING (true)",
            "PREPARE p AS SELECT 1",
            "COPY (SELECT 1) TO STDOUT",
        ] {
            assert!(defers(sql, NESTED_WRITE), "{sql}");
            assert!(defers(sql, "relation \"nope\" does not exist"), "{sql}");
        }
        for sql in [
            "WITH w AS (SELECT 1) DELETE FROM t",
            "EXPLAIN SELECT 1",
            "DECLARE c CURSOR FOR SELECT 1",
            "CREATE TABLE x AS SELECT 1",
            "CREATE MATERIALIZED VIEW m AS SELECT 1",
        ] {
            assert!(!defers(sql, NESTED_WRITE), "{sql}");
        }
    }

    #[test]
    fn a_utility_statement_meets_its_type_checks_when_it_runs() {
        let len = "length for type varchar must be at least 1";
        for sql in [
            "CREATE TABLE x (a varchar(0))",
            "ALTER TABLE t ADD COLUMN z varchar(0)",
            "CREATE VIEW v AS SELECT 'a'::varchar(0)",
            "CREATE DOMAIN d AS varchar(0)",
        ] {
            assert!(defers(sql, len), "{sql}");
        }
        for sql in [
            "SELECT 'a'::varchar(0)",
            "CREATE TABLE x AS SELECT 'a'::varchar(0)",
            "CREATE MATERIALIZED VIEW m AS SELECT 'a'::varchar(0)",
            "INSERT INTO t VALUES ('a'::varchar(0))",
        ] {
            assert!(!defers(sql, len), "{sql}");
        }
        assert!(!defers(
            "CREATE TABLE x (a varchar(0))",
            "syntax error at or near \"(\""
        ));
    }
}
