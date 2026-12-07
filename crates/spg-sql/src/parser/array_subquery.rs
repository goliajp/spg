use alloc::boxed::Box;

use super::{CallSyntax, Expr, ParseError, Parser, SelectItem, Statement, Token, parse_statement};

impl Parser {
    /// `ARRAY(<subquery>)` after `array`, as the scalar subquery `SELECT
    /// array_agg(c) FROM (<subquery>) AS t(c)`; out of line to keep the large
    /// `Statement` off parse_atom's recursive frame.
    #[inline(never)]
    pub(super) fn parse_array_subquery(&mut self) -> Result<Expr, ParseError> {
        self.advance(); // consume `(`
        let is_with = matches!(self.peek(), Token::Ident(w) | Token::QuotedIdent(w)
            if w.eq_ignore_ascii_case("with"));
        let sub = if is_with {
            self.advance(); // WITH
            self.parse_with_cte_then_select()?
        } else {
            self.parse_select_stmt()?
        };
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' to close ARRAY(subquery), got {:?}",
                self.peek()
            )));
        }
        self.advance(); // consume `)`
        // the subquery goes into the wrapper as parsed, so its tokens keep
        // their places in the statement as written
        let Statement::Select(inner) = sub else {
            return Err(self.err("ARRAY(subquery) body must be a SELECT".into()));
        };
        let wrapper =
            "SELECT array_agg(\"__spg_arr_c\") FROM (SELECT 1) AS \"__spg_arr_t\"(\"__spg_arr_c\")";
        let Ok(Statement::Select(mut sel)) = parse_statement(wrapper) else {
            unreachable!("the ARRAY(subquery) wrapper parses");
        };
        let [
            SelectItem::Expr {
                expr: Expr::FunctionCall { syntax, .. },
                ..
            },
        ] = sel.items.as_mut_slice()
        else {
            unreachable!("the wrapper projects a single aggregate");
        };
        *syntax = CallSyntax::ArraySubquery;
        let from = sel.from.as_mut().expect("the wrapper has a FROM");
        from.primary.lateral_subquery = Some(Box::new(inner));
        Ok(Expr::ScalarSubquery(Box::new(sel)))
    }
}
