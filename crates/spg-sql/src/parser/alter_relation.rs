//! `ALTER {VIEW | MATERIALIZED VIEW | FUNCTION | SCHEMA} … RENAME TO |
//! OWNER TO`, and `ALTER SEQUENCE`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// After `ALTER {VIEW | MATERIALIZED | FUNCTION | SCHEMA}`, where
    /// [`Self::alter_renames_or_owns`] saw `RENAME` or `OWNER` ahead.
    pub(super) fn parse_alter_rename_or_owner(
        &mut self,
        word: &str,
    ) -> Result<Statement, ParseError> {
        use crate::ast::AlterObjectKind as K;
        let kind = match word {
            "view" => K::View,
            "function" => K::Function,
            "schema" => K::Schema,
            _ => {
                // MATERIALIZED VIEW: the lookahead saw `view`
                self.advance();
                K::MaterializedView
            }
        };
        let relation = matches!(kind, K::View | K::MaterializedView);
        let if_exists = relation && self.parse_if_exists();
        // 9.0.2 (C9) — a view's name is a relation name; its
        // schema is kept. A function keeps the older reading.
        let name = if matches!(kind, K::Function) {
            self.expect_routine_name()?
        } else if matches!(kind, K::Schema) {
            self.expect_ident_like()?
        } else {
            self.expect_relation_name()?
        };
        // a function's signature picks the overload
        let args = if !matches!(self.peek(), Token::LParen) {
            None
        } else if matches!(kind, K::Function) {
            Some(self.parse_function_signature_types()?)
        } else {
            self.skip_balanced_parens();
            None
        };
        if let Some(stmt) = self.parse_view_rename_column(&kind, &name, if_exists)? {
            return Ok(stmt);
        }
        if matches!(self.peek(), Token::Ident(k) | Token::QuotedIdent(k)
            if k.eq_ignore_ascii_case("rename"))
        {
            let new_name = self.parse_rename_to_name()?;
            return Ok(Statement::AlterObjectRename {
                if_exists,
                kind,
                name,
                args,
                new_name,
            });
        }
        let role = self.parse_owner_to_role()?;
        Ok(Statement::AlterObjectOwner {
            if_exists,
            kind,
            name,
            args,
            role,
        })
    }

    /// 9.0.0 — does an `ALTER VIEW` / `ALTER MATERIALIZED VIEW` /
    /// `ALTER FUNCTION` / `ALTER SCHEMA` continue with `OWNER` or `RENAME`?
    ///
    /// The ALTER dispatch is a `match self.advance()`, so by the time a
    /// guard runs the object keyword is already consumed and the cursor
    /// is on what follows it: `VIEW` for the MATERIALIZED spelling, the
    /// object's name otherwise.
    pub(super) fn alter_renames_or_owns(&self, word: &str) -> bool {
        let (materialized, view) = (
            word.eq_ignore_ascii_case("materialized"),
            word.eq_ignore_ascii_case("view"),
        );
        let mut i = self.pos;
        if materialized {
            if !matches!(self.tokens.get(i),
                Some(Token::Ident(s) | Token::QuotedIdent(s)) if s.eq_ignore_ascii_case("view"))
            {
                return false;
            }
            i += 1;
        }
        if (view || materialized) && self.if_exists_at(i) {
            i += 2;
        }
        // The object name, then a function's argument list.
        i += 1;
        // 9.0.2 (C9) — a QUALIFIED name is three tokens, and the lookahead
        // stepped over one: `ALTER VIEW sw.v RENAME TO v2` missed this arm
        // and fell into the pg_dump no-op tail, which reported success and
        // renamed nothing.
        while matches!(self.tokens.get(i), Some(Token::Dot))
            && matches!(
                self.tokens.get(i + 1),
                Some(Token::Ident(_) | Token::QuotedIdent(_))
            )
        {
            i += 2;
        }
        if matches!(self.tokens.get(i), Some(Token::LParen)) {
            let mut depth = 0i32;
            while let Some(t) = self.tokens.get(i) {
                match t {
                    Token::LParen => depth += 1,
                    Token::RParen => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        matches!(self.tokens.get(i),
            Some(Token::Ident(s) | Token::QuotedIdent(s))
                if s.eq_ignore_ascii_case("owner") || s.eq_ignore_ascii_case("rename"))
    }

    fn if_exists_at(&self, i: usize) -> bool {
        let word = |at: usize, w: &str| {
            matches!(self.tokens.get(at),
            Some(Token::Ident(s)) if s.eq_ignore_ascii_case(w))
        };
        word(i, "if") && word(i + 1, "exists")
    }

    /// 9.0.0 — step over a balanced `( … )` group at the cursor.
    pub(super) fn skip_balanced_parens(&mut self) {
        let mut depth = 0i32;
        while !matches!(self.peek(), Token::Eof) {
            match self.peek() {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                _ => {}
            }
            self.advance();
            if depth == 0 {
                return;
            }
        }
    }

    /// 9.0.0 — `RENAME TO <name>`, with the cursor on `RENAME`.
    pub(super) fn parse_rename_to_name(&mut self) -> Result<String, ParseError> {
        self.advance();
        if matches!(self.peek(), Token::To) {
            self.advance();
        } else {
            self.expect_keyword_ident("to")?;
        }
        self.expect_ident_like()
    }

    /// 9.0.0 — `OWNER TO <role>`, with the cursor on `OWNER`. Five ALTER
    /// forms carry it and each had its own copy; the domain and sequence
    /// ones only validated the role name, and the view / type / function
    /// ones fell into the consume-to-boundary tail and did nothing at
    /// all, so a dump restored them under the restoring role.
    pub(super) fn parse_owner_to_role(&mut self) -> Result<crate::ast::RoleSpec, ParseError> {
        self.advance();
        if matches!(self.peek(), Token::To) {
            self.advance();
        } else {
            self.expect_keyword_ident("to")?;
        }
        self.parse_role_spec()
    }

    pub(super) fn parse_alter_sequence_after_keyword(&mut self) -> Result<Statement, ParseError> {
        let if_exists = self.parse_if_exists();
        // a relation name, so a written schema is kept (pg_dump's `sa.s_id_seq`)
        let name = self.expect_relation_name()?;
        if let Some(stmt) =
            self.parse_set_schema(crate::ast::AlterObjectKind::Sequence, &name, if_exists)?
        {
            return Ok(stmt);
        }
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("owner")) {
            let role = self.parse_owner_to_role()?;
            return Ok(Statement::AlterObjectOwner {
                if_exists,
                kind: crate::ast::AlterObjectKind::Sequence,
                name,
                args: None,
                role,
            });
        }
        // v7.39 (read01 round 49) — `RENAME TO new`; mutually exclusive with
        // the option list (PG allows only one or the other).
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("rename")) {
            self.advance();
            if matches!(self.peek(), Token::To) {
                self.advance();
            } else {
                self.expect_keyword_ident("to")?;
            }
            let new = self.expect_ident_like()?;
            return Ok(Statement::AlterSequence(
                crate::ast::AlterSequenceStatement {
                    name,
                    if_exists,
                    options: crate::ast::SequenceOptions::default(),
                    rename_to: Some(new),
                    logged: None,
                },
            ));
        }
        // `SET LOGGED` / `SET UNLOGGED`
        let logged = match self.tokens.get(self.pos + 1) {
            Some(Token::Ident(w)) if self.peek_keyword_ident("set") => {
                Some(w.to_ascii_lowercase()).filter(|w| w == "logged" || w == "unlogged")
            }
            _ => None,
        };
        if logged.is_some() {
            self.advance();
            self.advance();
        }
        let options = self.parse_sequence_options(/* allow_restart = */ true)?;
        Ok(Statement::AlterSequence(
            crate::ast::AlterSequenceStatement {
                name,
                if_exists,
                options,
                rename_to: None,
                logged: logged.map(|w| w == "logged"),
            },
        ))
    }
}
