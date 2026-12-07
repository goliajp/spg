use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterTableStatement, AlterTableTarget, ColumnPosition, Statement};
use crate::lexer::Token;

impl Parser {
    /// `ALTER TABLE [IF EXISTS] [ONLY] <name> <subaction>[, …]`.
    pub(super) fn parse_alter_table_after_keyword(&mut self) -> Result<Statement, ParseError> {
        let if_exists = self.parse_if_exists();
        let only = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("only"));
        if only {
            self.advance();
        }
        let table_name = self.expect_relation_name()?;
        let mut targets: Vec<AlterTableTarget> = Vec::new();
        let mut has_ignored_subaction = false;
        loop {
            let subaction = self.parse_alter_table_subaction()?;
            has_ignored_subaction |= subaction.is_empty();
            // ADD COLUMN with inline REFERENCES emits both an
            // AddColumn and an AddForeignKey subaction; the helper returns 1 or 2 items.
            targets.extend(subaction);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
                continue;
            }
            break;
        }
        if has_ignored_subaction {
            // an ignored subaction might require a stronger lock than fillfactor does
            targets.retain(|target| !matches!(target, AlterTableTarget::SetFillFactor(_)));
        }
        Ok(Statement::AlterTable(AlterTableStatement {
            name: table_name,
            if_exists,
            only,
            targets,
            view: false,
        }))
    }

    /// v7.39.9 — MySQL's `FIRST` / `AFTER <col>` trailer on ADD /
    /// MODIFY / CHANGE COLUMN. Absent is the PostgreSQL form, which appends.
    pub(super) fn parse_column_position(&mut self) -> Option<ColumnPosition> {
        match self.peek() {
            Token::Ident(s) if s.eq_ignore_ascii_case("first") => {
                self.advance();
                Some(ColumnPosition::First)
            }
            Token::Ident(s) if s.eq_ignore_ascii_case("after") => {
                self.advance();
                let name = self.expect_ident_like().ok()?;
                Some(ColumnPosition::After(name))
            }
            _ => None,
        }
    }

    /// Parse MODIFY or CHANGE, keeping whether the definition included REFERENCES.
    pub(super) fn parse_modify_column(&mut self) -> Result<(AlterTableTarget, bool), ParseError> {
        let changing = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("change"));
        self.advance();
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("column")) {
            self.advance();
        }
        let old_name = if changing {
            Some(self.expect_ident_like()?)
        } else {
            None
        };
        let (definition, fks) = self.parse_column_def_with_fk()?;
        let column = old_name.unwrap_or_else(|| definition.name.clone());
        let rename_to = changing.then(|| definition.name.clone());
        let position = self.parse_column_position();
        Ok((
            AlterTableTarget::ModifyColumn {
                column,
                rename_to,
                definition,
                position,
            },
            !fks.is_empty(),
        ))
    }
}
