use alloc::{boxed::Box, string::ToString};

use super::{ParseError, Parser, TableRef, Token};

impl Parser {
    pub(super) fn parse_derived_values(&mut self) -> Result<TableRef, ParseError> {
        self.advance(); // (
        self.advance(); // VALUES
        let head = self.parse_values_rows_body()?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after VALUES list, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (alias_ident, column_aliases) = self.parse_optional_alias_with_columns()?;
        let name = alias_ident.clone().unwrap_or_else(|| "values".to_string());
        Ok(TableRef {
            name,
            alias: alias_ident,
            unnest_column_aliases: column_aliases,
            written_values: !self.mysql_dialect,
            lateral_subquery: Some(Box::new(head)),
            ..Default::default()
        })
    }
}
