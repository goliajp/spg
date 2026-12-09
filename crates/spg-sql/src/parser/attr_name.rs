//! A name written after a dot in a column or field reference. PostgreSQL
//! reads any keyword there, reserved ones included, as the name itself:
//! `t.order` is the column `order` of `t`, as MySQL reads it too.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// Whether the token at `k` can be such a name.
    pub(super) fn is_attr_name(&self, k: usize) -> bool {
        self.tokens.get(k).is_some_and(|t| {
            matches!(t, Token::Ident(_) | Token::QuotedIdent(_))
                || crate::lexer::keyword_text(t).is_some()
        })
    }

    /// The name after a dot; a keyword is its own lowercase spelling.
    pub(super) fn expect_attr_name(&mut self) -> Result<String, ParseError> {
        if let Some(text) = self
            .tokens
            .get(self.pos)
            .and_then(crate::lexer::keyword_text)
        {
            self.advance();
            return Ok(String::from(text));
        }
        self.expect_one_ident()
    }

    /// The last of the names after a dot, a fourth part dropping the one
    /// before it as a qualifier has always been dropped here.
    pub(super) fn expect_last_attr_name(&mut self) -> Result<String, ParseError> {
        let name = self.expect_attr_name()?;
        if matches!(self.peek(), Token::Dot) && self.is_attr_name(self.pos + 1) {
            self.advance();
            return self.expect_attr_name();
        }
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use crate::ast::{ColumnName, Expr, SelectItem, Statement};
    use crate::parser::parse_statement;

    fn first_item(sql: &str) -> ColumnName {
        let Ok(Statement::Select(s)) = parse_statement(sql) else {
            panic!("{sql}: not a query");
        };
        match &s.items[0] {
            SelectItem::Expr {
                expr: Expr::Column(c),
                ..
            } => c.clone(),
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn a_reserved_keyword_after_a_dot_is_a_column_name() {
        let c = first_item("SELECT t.order FROM t");
        assert_eq!(
            (c.qualifier.as_deref(), c.name.as_str()),
            (Some("t"), "order")
        );
        let c = first_item("SELECT x.SELECT FROM t x");
        assert_eq!(
            (c.qualifier.as_deref(), c.name.as_str()),
            (Some("x"), "select")
        );
        let c = first_item("SELECT public.t.from FROM t");
        assert_eq!(c.name, "from".to_string());
    }

    #[test]
    fn a_keyword_qualified_conflict_target_is_a_syntax_error_after_it() {
        for (sql, at) in [
            (
                "INSERT INTO t VALUES (1) ON CONFLICT (t.order) DO NOTHING",
                13,
            ),
            (
                "INSERT INTO a VALUES (1) ON CONFLICT (a.index) DO NOTHING",
                13,
            ),
            (
                "INSERT INTO t VALUES (1) ON CONFLICT (t.order COLLATE \"C\") DO NOTHING",
                13,
            ),
        ] {
            let e = parse_statement(sql).unwrap_err();
            assert_eq!(e.token_pos, at, "{sql}: {e:?}");
        }
        parse_statement("INSERT INTO t VALUES (1) ON CONFLICT ((t.order)) DO NOTHING").unwrap();
    }
}
