//! The `COLLATE` clause after an expression.

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use super::{ParseError, Parser};
use crate::ast::{CastTarget, Expr, SrcToken};
use crate::lexer::Token;

impl Parser {
    /// `expr COLLATE name`, the keyword next; a conflict is reported at the keyword.
    pub(super) fn collate_postfix(&mut self, expr: Expr) -> Result<Expr, ParseError> {
        let keyword = self.pos;
        self.advance();
        // PG's grammar takes no type_func_name keyword unquoted here (`COLLATE binary`)
        if !self.mysql_dialect
            && !self.stored_text
            && matches!(self.peek(), Token::Ident(s) if crate::keywords::is_type_func_name(s))
        {
            return Err(self.err_at(
                self.pos,
                "expected collation name after COLLATE".to_string(),
            ));
        }
        let mut cname = match self.advance() {
            Token::Ident(s) | Token::QuotedIdent(s) | Token::String(s) => s,
            other => {
                return Err(self.err(alloc::format!(
                    "expected collation name after COLLATE, got {other:?}"
                )));
            }
        };
        // v7.39 (round 539) — a SCHEMA-QUALIFIED collation, which
        // is how `pg_dump` writes the default one:
        // `… COLLATE pg_catalog.default`. Reading a single token
        // left the SCHEMA as the name, so the clause was refused
        // as an unsupported locale collation and no dump ran.
        let mut in_catalog = false;
        if matches!(self.peek(), Token::Dot) {
            // `pg_catalog.` names a built-in and is dropped from the name, the
            // node's token remembering it; any other schema stays, for the
            // engine to resolve
            let schema = cname.clone();
            self.advance();
            cname = match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) | Token::String(s) => s,
                // `default` lexes as a KEYWORD, and it is the name
                // pg_dump writes — the same trap round 535 hit with
                // TABLE / INDEX / FULL.
                Token::Default => alloc::string::String::from("default"),
                other => {
                    return Err(self.err(alloc::format!(
                        "expected collation name after COLLATE, got {other:?}"
                    )));
                }
            };
            in_catalog = schema.eq_ignore_ascii_case("pg_catalog");
            if !in_catalog {
                cname = alloc::format!("{schema}{}{cname}", crate::namespace::SEP);
            }
        }
        let lc = cname.to_ascii_lowercase();
        // a per-expression MySQL collation override. `… COLLATE utf8mb4_bin` (any `_bin`
        // family / `binary`) forces byte-wise, which is exactly what `BINARY expr` does —
        // lower onto that so every fold site (comparison, LIKE, ORDER BY) suppresses via
        // `is_binary_coerced`. A `_ci` family override folds, and under the MySQL dialect
        // the default already folds, so it absorbs as a no-op; likewise the C / byte-order
        // spellings. v7.39.2 — against MySQL's own list, not against the shape of the name.
        // `nosuch_bin` took this shortcut and became a BINARY cast; `nosuch_ci` took the
        // one below and was absorbed as a no-op. Either way the client named a collation
        // that does not exist and was told nothing. An unknown name now falls through to
        // the node, and the engine refuses it.
        let real = crate::charset::is_mysql_collation(&lc);
        // `binary` lowers; a `_bin` COLLATION does not: on MySQL
        // 9.7.2 `utf8mb4_bin` pads trailing spaces and the BINARY cast
        // does not, so the node keeps the name for `text_compare_of`
        // to read padding and case folding apart.
        if self.mysql_dialect && real && lc == "binary" {
            return Ok(Expr::Cast {
                expr: Box::new(expr),
                target: CastTarget::Named("binary".to_string()),
            });
        }
        // A MySQL or SPG spelling names no collation on the PostgreSQL wire, in
        // any statement; refusing it here, ahead of the ORDER BY key channel,
        // covers every expression position. A stored expression keeps it.
        let left =
            !in_catalog && (self.left_collations.as_ref()).is_none_or(|l| l.contains(&cname));
        if !self.mysql_dialect
            && !self.stored_text
            && !left
            && (real || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase"))
        {
            let shown = if in_catalog {
                alloc::format!("pg_catalog.{cname}")
            } else {
                cname
            };
            return Err(self.err_at(
                keyword,
                alloc::format!("collation \"{shown}\" for encoding \"UTF8\" does not exist"),
            ));
        }
        let mysql_ci = self.mysql_dialect
            && ((real && lc.ends_with("_ci"))
                || matches!(lc.as_str(), "case_insensitive" | "nocase"));
        // v7.39 (round 691/692) — inside an ORDER BY key EVERY name
        // goes to the lowering channel, the byte-order spellings
        // included. Round 691 recorded only the names the old
        // allow-list rejected, which left `ORDER BY a COLLATE "C"`
        // absorbed as a no-op — and once a column could declare a
        // collation, absorbing the clause meant the COLUMN's
        // collation won where the query had asked for bytes.
        // a key keeps its `pg_catalog.`, which the engine strips once resolved
        if in_catalog && self.in_order_by_key {
            cname = alloc::format!("pg_catalog{}{cname}", crate::namespace::SEP);
        }
        if self.in_order_by_key && !mysql_ci {
            // `pg_catalog."C"` is `"C"`
            let bare = |n: &str| {
                let at = n
                    .strip_prefix("pg_catalog")
                    .and_then(|r| r.strip_prefix(crate::namespace::SEP));
                String::from(at.unwrap_or(n))
            };
            let then = self.order_key_collation.as_deref().map(bare);
            if let Some(first) = then.filter(|f| *f != bare(&cname)) {
                let msg = alloc::format!(
                    "collation mismatch between explicit collations \"{first}\" and \"{}\"",
                    bare(&cname)
                );
                return Err(self.err_at(keyword, msg));
            }
            self.order_key_collation = Some(cname);
            return Ok(expr);
        }
        // v7.39.2 — the clause becomes a node: dropping a byte-order collation
        // changed answers (`'a' COLLATE "C" < 'B'`), and only the engine knows
        // the database's collation, so it decides whether the clause matters.
        // Names a user can create are the engine's to resolve.
        // the node is built for every name, a MySQL `_ci` too: only
        // the comparison knows which collation it would use anyway
        Ok(Expr::Collate {
            expr: Box::new(expr),
            collation: cname,
            token: if in_catalog {
                SrcToken::at(keyword).in_catalog()
            } else {
                SrcToken::at(keyword)
            },
        })
    }

    /// PostgreSQL's BETWEEN takes a restricted expression for its lower
    /// bound, without COLLATE, so one written there outside parentheses is
    /// a syntax error. Where such a COLLATE stands, looked for before the
    /// bound is read (reading it spends the tokens). Releases before 9.2.0
    /// accepted one there, so a statement they logged replays as written.
    pub(super) fn collate_in_bound(&self) -> Option<usize> {
        if self.mysql_dialect || self.older_release {
            return None;
        }
        let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let mut depth = 0usize;
        for (i, t) in self.tokens.iter().enumerate().skip(self.pos) {
            match t {
                Token::LParen | Token::LBracket => depth += 1,
                _ if word(t, "case") => depth += 1,
                Token::RParen | Token::RBracket => depth = depth.checked_sub(1)?,
                _ if word(t, "end") => depth = depth.checked_sub(1)?,
                Token::And | Token::Comma | Token::Semicolon | Token::Eof if depth == 0 => {
                    return None;
                }
                _ if depth == 0 && word(t, "collate") => return Some(i),
                _ => {}
            }
        }
        None
    }

    /// Refuses the COLLATE [`Parser::collate_in_bound`] found once the
    /// bound that holds it has been read.
    pub(super) fn refuse_collate_in_bound(&self, at: Option<usize>) -> Result<(), ParseError> {
        match at {
            Some(i) if i < self.pos => {
                Err(self.err_at(i, String::from("unexpected token in a BETWEEN bound")))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lexer::Dialect;
    use crate::parser::{parse_statement, parse_statement_with};

    #[test]
    fn a_between_lower_bound_takes_no_collate() {
        let e =
            parse_statement("SELECT 1 WHERE 'a' BETWEEN 'b' COLLATE \"C\" AND 'c'").unwrap_err();
        assert_eq!(e.token_pos, 6, "{e:?}");
        for ok in [
            "SELECT 1 WHERE 'a' BETWEEN ('b' COLLATE \"C\") AND 'c'",
            "SELECT 1 WHERE 'a' COLLATE \"C\" BETWEEN 'b' AND 'c' COLLATE \"C\"",
        ] {
            parse_statement(ok).unwrap();
        }
    }

    #[test]
    fn an_older_release_between_bound_keeps_its_collate() {
        let older = Dialect {
            older_release: true,
            ..Dialect::PG
        };
        parse_statement_with(
            "UPDATE t SET a = 1 WHERE a BETWEEN b COLLATE \"C\" AND 'z'",
            older,
        )
        .unwrap();
    }
}
