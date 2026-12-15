//! MySQL's `ALTER [ALGORITHM = …] [DEFINER = …] [SQL SECURITY …] VIEW v
//! [(cols)] AS select [WITH CHECK OPTION]`: CREATE VIEW's clauses, replacing
//! a view that is there.

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// After `ALTER`: MySQL's redefinition of a view; `None` for any other
    /// ALTER, `ALTER VIEW v RENAME TO …` among them.
    pub(super) fn mysql_alter_view(&mut self) -> Result<Option<Statement>, ParseError> {
        if !self.mysql_dialect {
            return Ok(None);
        }
        let prefixed = matches!(self.peek(), Token::Ident(s) if Self::starts_mysql_view_prefix(s));
        let mut security = None;
        if prefixed {
            security = self.consume_mysql_view_prefix()?.security;
            self.expect_keyword_ident("view")?;
        } else if self.peek_keyword_ident("view") && self.defines_view_next() {
            self.advance();
        } else {
            return Ok(None);
        }
        let parsed = self.parse_create_view_after_keyword(true, false, false)?;
        let Statement::CreateView(mut view) =
            super::mysql_view_prefix::with_security(parsed, security)
        else {
            unreachable!("CREATE VIEW's clauses make a view")
        };
        view.alter = true;
        Ok(Some(Statement::CreateView(view)))
    }

    /// At `VIEW`: `v` or `db.v`, then a column list or `AS`.
    fn defines_view_next(&self) -> bool {
        let at = |n: usize| self.tokens.get(self.pos + n);
        let name = |t: Option<&Token>| matches!(t, Some(Token::Ident(_) | Token::QuotedIdent(_)));
        let after = if matches!(at(2), Some(Token::Dot)) && name(at(3)) {
            at(4)
        } else {
            at(2)
        };
        name(at(1)) && matches!(after, Some(Token::LParen | Token::As))
    }
}
