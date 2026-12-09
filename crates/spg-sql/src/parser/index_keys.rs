//! The shape the grammar gives an index key. PostgreSQL's: a column, a call
//! or a parenthesised expression, so `CREATE INDEX i ON t (id + 1)` is a
//! syntax error at `+` and `(1 + 1)` at `1`. MySQL's: a column, a column
//! prefix `s(5)` or a parenthesised expression, so a bare `lower(s)` is an
//! error at its argument.

use alloc::string::String;

use super::{IndexElem, ParseError, Parser};
use crate::ast::{Expr, Literal};
use crate::lexer::Token;

impl Parser {
    /// Where the key about to be parsed starts, when its shape is to be
    /// checked: not a parenthesised expression, nor PostgreSQL's CAST.
    pub(super) fn index_key_start(&self) -> Result<Option<usize>, ParseError> {
        let cast = !self.mysql_dialect
            && matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("cast"));
        if cast || matches!(self.peek(), Token::LParen) {
            return Ok(None);
        }
        // a keyword PostgreSQL leaves unreserved (`release`) names a column here too
        if !matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_))
            && super::unreserved_keyword_text(self.peek()).is_none()
        {
            return Err(self.err(String::from("unexpected token in an index key")));
        }
        Ok(Some(self.pos))
    }

    /// A key read from `start` of no shape the grammar gives is refused: at
    /// the token after its leading column or call, or at a MySQL call's
    /// first argument. A MySQL column prefix answers its length.
    pub(super) fn index_key_end(
        &mut self,
        start: Option<usize>,
        key: &Expr,
    ) -> Result<Option<u32>, ParseError> {
        let Some(start) = start else {
            return Ok(None);
        };
        let at = match key {
            Expr::Column(_) => return Ok(None),
            Expr::FunctionCall { name, args, .. } if self.mysql_dialect => {
                if let [Expr::Literal(Literal::Integer(n))] = args.as_slice()
                    && !name.contains('.')
                    && let Ok(n) = u32::try_from(*n)
                {
                    return Ok(Some(n));
                }
                start + 2
            }
            Expr::FunctionCall { .. } | Expr::Extract { .. } if !self.mysql_dialect => {
                return Ok(None);
            }
            _ => {
                let resume = self.pos;
                self.pos = start;
                let _ = self.parse_atom();
                core::mem::replace(&mut self.pos, resume)
            }
        };
        Err(self.err_at(at, String::from("unexpected token in an index key")))
    }

    /// An element of an ON CONFLICT target: PG's grammar reads a full index
    /// element and then refuses the ordering clauses (measured on 18.6). A
    /// qualified name is not an element; it starts a call, so the token
    /// after it is the error. A release before 9.2.0 took one, and logged
    /// a rule holding it, so a statement it logged reads as it did.
    pub(super) fn parse_conflict_target_elem(&mut self) -> Result<IndexElem, ParseError> {
        if !self.mysql_dialect
            && !self.older_release
            && let Some(at) = self.after_qualified_name()
        {
            return Err(self.err_at(at, String::from("unexpected token in an index key")));
        }
        let elem = self.parse_index_elem()?;
        if elem.order.descending || elem.order.nulls_first.is_some() {
            return Err(self.err("ASC/DESC is not allowed in ON CONFLICT clause".into()));
        }
        Ok(elem)
    }

    /// The token after a dotted name starting here that no `(` follows;
    /// the parts after a dot may be any keyword (`t.order`).
    fn after_qualified_name(&self) -> Option<usize> {
        let mut k = self.pos;
        let first = self.tokens.get(k)?;
        if !matches!(first, Token::Ident(_) | Token::QuotedIdent(_))
            && super::unreserved_keyword_text(first).is_none()
        {
            return None;
        }
        while matches!(self.tokens.get(k + 1), Some(Token::Dot)) && self.is_attr_name(k + 2) {
            k += 2;
        }
        let call = matches!(self.tokens.get(k + 1), Some(Token::LParen));
        (k > self.pos && !call).then_some(k + 1)
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use crate::lexer::Dialect;
    use crate::parser::{parse_statement, parse_statement_with, parse_stored_statement};

    const RULE: &str = "CREATE RULE r AS ON INSERT TO src DO ALSO \
                        INSERT INTO u VALUES (new.a, 'r') ON CONFLICT (u.a) DO NOTHING";
    const INSERT: &str = "INSERT INTO u VALUES (1, 'x') ON CONFLICT (public.u.a) DO NOTHING";

    #[test]
    fn a_client_qualified_conflict_target_is_a_syntax_error() {
        for sql in [RULE, INSERT] {
            let e = parse_statement(sql).unwrap_err();
            assert!(
                e.message.contains("syntax error at or near \")\""),
                "{sql}: {e:?}"
            );
        }
    }

    #[test]
    fn an_older_release_qualified_conflict_target_reads_as_it_did() {
        let older = Dialect {
            older_release: true,
            ..Dialect::PG
        };
        for sql in [RULE, INSERT] {
            // a rule keeps its commands as printed, the target parenthesised
            let stmt = parse_statement_with(sql, older).unwrap();
            assert_eq!(parse_stored_statement(&stmt.to_string()).unwrap(), stmt);
        }
    }
}
