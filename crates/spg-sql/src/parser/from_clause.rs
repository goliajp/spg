use alloc::boxed::Box;

use super::{ParseError, Parser};
use crate::ast::{FromClause, FromJoin, SelectItem};
use crate::lexer::Token;

impl Parser {
    pub(super) fn select_from(
        &mut self,
        items: &[SelectItem],
    ) -> Result<Option<FromClause>, ParseError> {
        // Older statements can name an actual table here.
        if self.mysql_dialect
            && !self.older_release
            && !self.stored_text
            && matches!(self.peek(), Token::Ident(name) if name.eq_ignore_ascii_case("dual"))
            && !matches!(self.tokens.get(self.pos + 1), Some(Token::Dot))
        {
            if items
                .iter()
                .any(|item| matches!(item, SelectItem::Wildcard))
            {
                return Err(self.err("No tables used".into()));
            }
            self.advance();
            return Ok(None);
        }
        self.parse_from_clause().map(Some)
    }

    /// A primary table reference followed by a flat list of joined peers.
    pub(super) fn parse_from_clause(&mut self) -> Result<FromClause, ParseError> {
        let (mut primary, mut joins) = self.parse_first_from_item()?;
        let last = joins.last().map_or(&primary, |j: &FromJoin| &j.table);
        let primary_qual = last.alias.clone().unwrap_or_else(|| last.name.clone());
        joins.extend(self.parse_from_joins(&primary_qual)?);
        // in a join, an `each` call takes the table-function path, which
        // joins and reads the rows before it, as a function in FROM may
        if !joins.is_empty() {
            for t in core::iter::once(&mut primary).chain(joins.iter_mut().map(|j| &mut j.table)) {
                if let Some((name, arg)) = t.jsonb_each_text_arg.take() {
                    let correlated = Self::expr_has_any_column(&arg);
                    t.table_fn_call = Some(Box::new((name, alloc::vec![*arg])));
                    if correlated {
                        let aliases = t.unnest_column_aliases.clone();
                        *t = Self::wrap_correlated_srf(core::mem::take(t));
                        t.unnest_column_aliases = aliases;
                    }
                }
            }
        }
        Ok(FromClause { primary, joins })
    }
}
