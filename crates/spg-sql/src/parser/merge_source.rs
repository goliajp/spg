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

        let function = self.schema_function_at(0)
            || self.at_lateral_function()
            || matches!(self.tokens.get(self.pos + 1), Some(Token::LParen));
        let only = matches!(self.peek(), Token::Ident(word) if word.eq_ignore_ascii_case("only"))
            && matches!(
                self.tokens.get(self.pos + 1),
                Some(Token::Ident(_) | Token::QuotedIdent(_))
            );
        if !function && !only && !self.at_merge_catalog_source() {
            let relation = self.expect_relation_name()?;
            let (alias, columns) = self.parse_merge_source_aliases()?;
            return Ok(MergeSource {
                relation,
                alias,
                query: None,
                columns,
            });
        }

        let from = self.parse_table_ref_body()?;
        let named = from
            .lateral_subquery
            .as_deref()
            .filter(|_| from.renamed_relation)
            .and_then(|sub| sub.from.as_ref())
            .map_or(&from, |inner| &inner.primary);
        if named.as_of_segment.is_some() {
            return Err(self.err("AS OF SEGMENT is not supported in MERGE USING".into()));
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
        let (alias, columns) = self.parse_merge_source_aliases()?;
        Ok(MergeSource {
            relation: String::new(),
            alias,
            query: Some(Box::new(sub)),
            columns,
        })
    }

    fn at_merge_catalog_source(&self) -> bool {
        self.meta_qualified_at()
            .or_else(|| self.meta_bare_at())
            .is_some_and(|(name, shown)| name != shown)
    }

    fn parse_merge_source_aliases(&mut self) -> Result<(Option<String>, Vec<String>), ParseError> {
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
        Ok((source_alias, source_column_aliases))
    }
}
