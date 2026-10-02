//! The tail of `GRANT role TO member` and `REVOKE role FROM member`.

use super::{ParseError, Parser};
use crate::ast::RoleGrantOpts;
use crate::lexer::Token;

impl Parser {
    /// REVOKE's `{ADMIN | INHERIT | SET} OPTION FOR`, into `opts`.
    pub(super) fn parse_revoked_role_option(&mut self, opts: &mut RoleGrantOpts) {
        let Token::Ident(w) = self.peek().clone() else {
            return;
        };
        let option_for = matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(o)) if o.eq_ignore_ascii_case("option"))
            && matches!(self.tokens.get(self.pos + 2), Some(Token::For));
        if let Some(slot) = opts.slot(&w).filter(|_| option_for) {
            *slot = Some(false);
            self.advance();
            self.advance();
            self.advance();
        }
    }

    /// After the members: GRANT's `WITH opt {OPTION | TRUE | FALSE}, …`,
    /// either verb's `GRANTED BY role`, and REVOKE's `CASCADE | RESTRICT`.
    pub(super) fn parse_role_grant_tail(
        &mut self,
        grant: bool,
        opts: &mut RoleGrantOpts,
    ) -> Result<(), ParseError> {
        if grant && self.peek_keyword_ident("with") {
            self.advance();
            loop {
                let at = self.pos;
                let word = self.expect_ident_like()?;
                let slot = opts.slot(&word).ok_or_else(|| {
                    self.err_at(at, alloc::format!("unrecognized role option \"{word}\""))
                })?;
                *slot = Some(match self.advance() {
                    Token::True => true,
                    Token::False => false,
                    Token::Ident(v)
                        if v.eq_ignore_ascii_case("option") || v.eq_ignore_ascii_case("true") =>
                    {
                        true
                    }
                    Token::Ident(v) if v.eq_ignore_ascii_case("false") => false,
                    other => {
                        return Err(self.err(alloc::format!(
                            "expected OPTION, TRUE or FALSE, got {other:?}"
                        )));
                    }
                });
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
        }
        if self.peek_keyword_ident("granted") {
            self.advance();
            self.expect_keyword_ident("by")?;
            opts.granted_by = Some(self.parse_role_spec()?);
        }
        if !grant {
            match self.peek() {
                Token::Ident(w) if w.eq_ignore_ascii_case("cascade") => {
                    self.advance();
                    opts.cascade = true;
                }
                Token::Ident(w) if w.eq_ignore_ascii_case("restrict") => {
                    self.advance();
                }
                _ => {}
            }
        }
        Ok(())
    }
}
