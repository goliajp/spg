//! An expression in parentheses is pointed at inside them.

use super::{Text, word};
use crate::lexer::Token;

impl Text<'_> {
    /// The expression at token `i` without the parentheses around it: not a
    /// subquery's or a row's, which are part of it.
    pub(super) fn inside_parens(&self, mut i: usize) -> usize {
        while matches!(self.tokens.get(i), Some(Token::LParen)) {
            let at = self.depth[i] + 1;
            let mut inner = (i + 1..self.tokens.len()).take_while(|&k| self.depth[k] >= at);
            let query = matches!(self.tokens.get(i + 1), Some(Token::Select | Token::Values))
                || self.tokens.get(i + 1).is_some_and(|t| word(t, "with"));
            if query || inner.any(|k| self.depth[k] == at && matches!(self.tokens[k], Token::Comma))
            {
                break;
            }
            i += 1;
        }
        i
    }
}
