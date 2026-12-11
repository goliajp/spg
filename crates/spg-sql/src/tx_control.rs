//! Which transaction control a statement's text is, by its leading words.
//!
//! For hosts that have only the text at hand: a log record, a statement
//! about to be tried. Comments are skipped as the lexer skips them, so
//! `/* trace */ COMMIT` is the COMMIT it parses as.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxControl {
    Begin,
    /// `COMMIT` or `END`, perhaps `AND CHAIN`.
    Commit {
        chain: bool,
    },
    /// `ROLLBACK` or `ABORT` of the whole transaction.
    Rollback {
        chain: bool,
    },
    Savepoint,
    RollbackTo,
    Release,
}

impl TxControl {
    /// Does it end the transaction?
    #[must_use]
    pub fn ends(self) -> bool {
        matches!(self, Self::Commit { .. } | Self::Rollback { .. })
    }
}

/// The transaction control `sql` is, if it is any.
#[must_use]
pub fn tx_control(sql: &str) -> Option<TxControl> {
    let mut words = Words(sql);
    let first = words.next()?;
    let is = |w: &str| first.eq_ignore_ascii_case(w);
    if is("begin") {
        return Some(TxControl::Begin);
    }
    if is("start") {
        return (words.next()?.eq_ignore_ascii_case("transaction")).then_some(TxControl::Begin);
    }
    if is("savepoint") {
        return Some(TxControl::Savepoint);
    }
    if is("release") {
        return Some(TxControl::Release);
    }
    let commit = is("commit") || is("end");
    if !commit && !is("rollback") && !is("abort") {
        return None;
    }
    let mut next = words.next();
    let word = |n: Option<&str>, w: &str| n.is_some_and(|n| n.eq_ignore_ascii_case(w));
    if word(next, "prepared") {
        return None;
    }
    if word(next, "work") || word(next, "transaction") {
        next = words.next();
    }
    if !commit && word(next, "to") {
        return Some(TxControl::RollbackTo);
    }
    // followed by anything else it is not this statement
    let chain = word(next, "and")
        && word(words.next(), "chain")
        && matches!(statement_text(words.0).bytes().next(), None | Some(b';'));
    Some(if commit {
        TxControl::Commit { chain }
    } else {
        TxControl::Rollback { chain }
    })
}

/// The first word of `sql`, or `""`.
#[must_use]
pub fn head_word(sql: &str) -> &str {
    Words(sql).next().unwrap_or("")
}

/// The words of `sql` in order, skipping comments; a word ends at the first
/// character that is not alphanumeric or `_`, and a quoted name ends them.
pub fn words(sql: &str) -> impl Iterator<Item = &str> {
    Words(sql)
}

/// Whether a row-valued result from this SQL may carry a write that needs logging.
#[must_use]
pub fn sql_is_dmlish(sql: &str) -> bool {
    let head = head_word(sql).to_ascii_lowercase();
    match head.as_str() {
        "insert" | "update" | "delete" | "merge" => true,
        "explain" => matches!(
            crate::parser::parse_statement(sql),
            Ok(crate::ast::Statement::Explain(e)) if e.executed_dml().is_some()
        ),
        // A false positive only appends a harmless replayed statement.
        "with" => {
            let lower = sql.to_ascii_lowercase();
            ["insert", "update", "delete", "merge"]
                .iter()
                .any(|kw| lower.contains(kw))
        }
        _ => false,
    }
}

/// The words of a text up to the first thing that is neither a word nor
/// between words.
struct Words<'a>(&'a str);

impl<'a> Iterator for Words<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = statement_text(self.0);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        self.0 = &rest[end..];
        (end > 0).then(|| &rest[..end])
    }
}

/// `s` past its leading white space and comments.
#[must_use]
pub fn statement_text(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if s.starts_with("--") || s.starts_with('#') {
            s = s.split_once('\n').map_or("", |(_, rest)| rest);
        } else if s.starts_with("/*") {
            s = after_block_comment(s);
        } else {
            return s;
        }
    }
}

/// `s` past the block comment it starts with, and those nested in it.
fn after_block_comment(s: &str) -> &str {
    let (b, mut depth, mut i) = (s.as_bytes(), 0u32, 0);
    while i + 1 < b.len() {
        match &b[i..i + 2] {
            b"/*" => (depth, i) = (depth + 1, i + 2),
            b"*/" => (depth, i) = (depth - 1, i + 2),
            _ => i += 1,
        }
        if depth == 0 {
            return &s[i..];
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::{TxControl, head_word, tx_control};

    #[test]
    fn each_spelling() {
        let (commit, rollback) = (
            Some(TxControl::Commit { chain: false }),
            Some(TxControl::Rollback { chain: false }),
        );
        for (sql, want) in [
            ("BEGIN", Some(TxControl::Begin)),
            ("begin;isolation level serializable", Some(TxControl::Begin)),
            (
                "/* a /* b */ c */ -- d\n start transaction",
                Some(TxControl::Begin),
            ),
            ("START SLAVE", None),
            ("commit", commit),
            ("commit/* x */", commit),
            ("/*x*/ COMMIT WORK;", commit),
            ("END TRANSACTION AND NO CHAIN", commit),
            ("COMMIT PREPARED 'x'", None),
            (
                "commit /* x */ and chain",
                Some(TxControl::Commit { chain: true }),
            ),
            ("--x\nrollback", rollback),
            ("ABORT", rollback),
            (
                "abort work and chain",
                Some(TxControl::Rollback { chain: true }),
            ),
            ("commit and chain nonsense", commit),
            ("ROLLBACK TO s", Some(TxControl::RollbackTo)),
            (
                "rollback transaction to savepoint s",
                Some(TxControl::RollbackTo),
            ),
            ("savepoint \"a b\"", Some(TxControl::Savepoint)),
            ("release s", Some(TxControl::Release)),
            ("committed", None),
            ("SELECT 1 /* commit */", None),
            ("/* open", None),
            ("", None),
        ] {
            assert_eq!(tx_control(sql), want, "{sql:?}");
        }
        assert_eq!(head_word(" /* a */ Prepare x"), "Prepare");
    }
}
