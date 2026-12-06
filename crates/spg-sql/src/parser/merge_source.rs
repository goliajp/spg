use alloc::boxed::Box;
use alloc::format;

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{FromClause, SelectItem, SelectStatement, Statement};
use crate::lexer::Token;

pub(super) struct MergeSource {
    pub(super) relation: String,
    pub(super) alias: Option<String>,
    pub(super) query: Option<Box<SelectStatement>>,
    pub(super) columns: Vec<String>,
}

impl Parser {
    pub(super) fn parse_merge_source(&mut self) -> Result<MergeSource, ParseError> {
        if matches!(self.peek(), Token::LParen) {
            return self.parse_merge_subquery();
        }

        let from = self.parse_table_ref_body()?;
        let is_catalog = ["__spg_pg_", "__spg_info_", "__spg_mysql_"]
            .iter()
            .any(|prefix| from.name.starts_with(prefix));
        if from.names_a_relation() && !from.only && from.as_of_segment.is_none() && !is_catalog {
            let relation = if from.qualified && !crate::namespace::is_qualified(&from.name) {
                crate::namespace::written_relation_key(crate::namespace::PUBLIC, &from.name)
            } else {
                from.name
            };
            return Ok(MergeSource {
                relation,
                alias: from.alias,
                query: None,
                columns: Vec::new(),
            });
        }

        let alias = from
            .alias
            .clone()
            .unwrap_or_else(|| String::from(crate::namespace::bare_of(&from.name)));
        let query = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(FromClause {
                primary: from,
                joins: Vec::new(),
            }),
            ..SelectStatement::default()
        };
        Ok(MergeSource {
            relation: String::new(),
            alias: Some(alias),
            query: Some(Box::new(query)),
            columns: Vec::new(),
        })
    }

    fn parse_merge_subquery(&mut self) -> Result<MergeSource, ParseError> {
        self.advance(); // (
        // v7.39 (round 768, F31-D5) — `USING (VALUES …)`: the same constant-SELECT lowering the
        // derived-table parser uses (PG deletes through this form; it was a parse error).
        let inner = if matches!(self.peek(), Token::Values) {
            self.advance(); // VALUES
            Statement::Select(self.parse_values_rows_body()?)
        } else {
            self.parse_select_stmt()?
        };
        match self.advance() {
            Token::RParen => {}
            other => {
                return Err(self.err(format!(
                    "expected ')' after MERGE USING subquery, got {other:?}"
                )));
            }
        }
        let Statement::Select(sub) = inner else {
            return Err(self.err("MERGE USING subquery must be a SELECT".into()));
        };
        let source_alias = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s)
                if !s.eq_ignore_ascii_case("on") && !s.eq_ignore_ascii_case("as") =>
            {
                Some(self.expect_ident_like()?)
            }
            Token::As => {
                self.advance();
                Some(self.expect_ident_like()?)
            }
            _ => None,
        };
        // v7.39 (round 768, F31-D5) — optional positional column-alias
        // list after the source alias (`s(id, v)`).
        let mut source_column_aliases: Vec<String> = Vec::new();
        if source_alias.is_some() && matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                source_column_aliases.push(self.expect_ident_like()?);
                match self.peek() {
                    Token::Comma => {
                        self.advance();
                    }
                    Token::RParen => {
                        self.advance();
                        break;
                    }
                    other => {
                        return Err(self.err(format!(
                            "expected ',' or ')' in MERGE source column list, got {other:?}"
                        )));
                    }
                }
            }
        }
        Ok(MergeSource {
            relation: String::new(),
            alias: source_alias,
            query: Some(Box::new(sub)),
            columns: source_column_aliases,
        })
    }
}
