use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterTableTarget, SrcToken};
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_alter_column_set(
        &mut self,
        col_name: String,
        col_token: SrcToken,
    ) -> Result<Vec<AlterTableTarget>, ParseError> {
        // An earlier release logged this spelling without changing the column.
        if !self.mysql_dialect
            && !self.older_release
            && matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("data"))
        {
            self.advance();
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("type")) {
                return Err(self.err("expected TYPE after SET DATA".into()));
            }
            self.advance();
            return self.parse_alter_column_type(col_name, col_token);
        }
        // 9.0.0 — `SET GENERATED { ALWAYS | BY DEFAULT }`
        // changes an identity column's flavour. The SET
        // tail's catch-all swallowed it.
        if matches!(self.peek(),
            Token::Ident(g) if g.eq_ignore_ascii_case("generated"))
        {
            let kind = if matches!(self.tokens.get(self.pos + 1),
                Some(Token::Ident(k)) if k.eq_ignore_ascii_case("always"))
            {
                crate::ast::IdentityKind::Always
            } else {
                crate::ast::IdentityKind::ByDefault
            };
            self.consume_subaction();
            return Ok(alloc::vec![AlterTableTarget::AlterColumnSetIdentityKind {
                column: col_name,
                kind,
            }]);
        }
        // v7.37.18 (18.1 + 18.2) — proper lowering.
        match self.peek().clone() {
            Token::Default => {
                self.advance();
                let in_parens = self.mysql_dialect && matches!(self.peek(), Token::LParen);
                let default_expr = self.parse_expr(0)?;
                Ok(alloc::vec![AlterTableTarget::AlterColumnSetDefault {
                    column: col_name,
                    default_expr,
                    in_parens,
                }])
            }
            Token::Ident(s)
                if self.mysql_dialect
                    && (s.eq_ignore_ascii_case("visible")
                        || s.eq_ignore_ascii_case("invisible")) =>
            {
                self.advance();
                Ok(alloc::vec![AlterTableTarget::AlterColumnSetVisible {
                    column: col_name,
                    visible: s.eq_ignore_ascii_case("visible"),
                }])
            }
            Token::Not => {
                self.advance();
                if !matches!(self.peek(), Token::Null) {
                    return Err(self.err(alloc::format!(
                        "expected NULL after ALTER COLUMN SET NOT, got {:?}",
                        self.peek()
                    )));
                }
                self.advance();
                Ok(alloc::vec![AlterTableTarget::AlterColumnSetNotNull {
                    column: col_name,
                    name: None,
                    no_inherit: false,
                }])
            }
            // `SET EXPRESSION AS (expr)` (PG 17) — change a
            // stored generated column's expression and recompute existing rows.
            Token::Ident(s) if s.eq_ignore_ascii_case("expression") => {
                self.advance(); // EXPRESSION
                if matches!(self.peek(), Token::As) {
                    self.advance();
                }
                let expr = self.parse_expr(0)?;
                Ok(alloc::vec![AlterTableTarget::AlterColumnSetExpression {
                    column: col_name,
                    expr,
                }])
            }
            Token::Ident(s) if s.eq_ignore_ascii_case("statistics") => {
                self.advance();
                let target = if matches!(self.peek(), Token::Default) {
                    self.advance();
                    None
                } else {
                    Some(self.expect_signed_int()?)
                };
                Ok(alloc::vec![AlterTableTarget::AlterColumnSetStatistics {
                    column: col_name,
                    target,
                }])
            }
            Token::Ident(s)
                if s.eq_ignore_ascii_case("storage") || s.eq_ignore_ascii_case("compression") =>
            {
                self.advance();
                let name = if matches!(self.peek(), Token::Default) {
                    self.advance();
                    None
                } else {
                    Some(self.expect_ident_like()?)
                };
                let column = col_name;
                Ok(alloc::vec![if s.eq_ignore_ascii_case("storage") {
                    AlterTableTarget::AlterColumnSetStorage { column, name }
                } else {
                    AlterTableTarget::AlterColumnSetCompression { column, name }
                }])
            }
            // Keep accepting the existing attribute and identity options.
            Token::LParen => {
                self.consume_subaction();
                Ok(Vec::new())
            }
            Token::Ident(s)
                if !self.mysql_dialect
                    && !self.older_release
                    && matches!(
                        s.to_ascii_lowercase().as_str(),
                        "increment" | "minvalue" | "maxvalue" | "no" | "start" | "cache" | "cycle"
                    ) =>
            {
                self.consume_subaction();
                Ok(Vec::new())
            }
            _ if self.mysql_dialect || self.older_release => {
                self.consume_subaction();
                Ok(Vec::new())
            }
            _ => Err(self.err("expected an ALTER COLUMN SET action".into())),
        }
    }

    pub(super) fn parse_alter_column_type(
        &mut self,
        col_name: String,
        col_token: SrcToken,
    ) -> Result<Vec<AlterTableTarget>, ParseError> {
        // the type's trailing `COLLATE <name>` is kept: the engine re-collates
        let type_at = self.pos;
        let (new_type, _, _, user_type, coll, coll_explicit, coll_name, _, _, _, _, _, _, _) =
            self.parse_type_with_implied_flags()?;
        if let Some(w) = self.take_precision_warning(type_at) {
            self.retype_warnings.push((col_name.clone(), w));
        }
        let (time_precision, interval_fields) =
            (self.time_precision.take(), self.interval_fields.take());
        let (elem_len, array_ndims) = (self.elem_len.take(), self.array_ndims);
        let collation = if coll_explicit {
            coll_name.map(|n| (coll, n))
        } else {
            None
        };
        let using = if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("using")) {
            self.advance();
            Some(self.parse_expr(0)?)
        } else {
            None
        };
        Ok(alloc::vec![AlterTableTarget::AlterColumnType {
            column: col_name,
            column_token: col_token,
            new_type,
            user_type,
            using,
            collation,
            time_precision,
            interval_fields,
            elem_len,
            array_ndims,
        }])
    }
}
