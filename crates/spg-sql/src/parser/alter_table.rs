use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterTableStatement, AlterTableTarget, ColumnPosition, ModifyColumn, Statement};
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
        let targets = self.parse_alter_table_targets(!if_exists && !only)?;
        Ok(Statement::AlterTable(AlterTableStatement {
            name: table_name,
            if_exists,
            only,
            targets,
            view: false,
        }))
    }

    fn parse_alter_table_targets(
        &mut self,
        allow_copy: bool,
    ) -> Result<Vec<AlterTableTarget>, ParseError> {
        let mut targets: Vec<AlterTableTarget> = Vec::new();
        let mut has_ignored_subaction = false;
        let mut copy = false;
        let mut single_modify = false;
        loop {
            if self.mysql_dialect && self.at_alter_option("algorithm") {
                self.parse_copy_algorithm(copy)?;
                copy = true;
            } else if self.mysql_dialect && self.at_alter_option("modify") {
                let (target, plain) = self.parse_modify_column()?;
                single_modify = plain;
                targets.push(target);
            } else {
                let subaction = self.parse_alter_table_subaction()?;
                has_ignored_subaction |= subaction.is_empty();
                targets.extend(subaction);
            }
            if matches!(self.peek(), Token::Comma) {
                self.advance();
                continue;
            }
            break;
        }
        if copy {
            match targets.as_mut_slice() {
                [AlterTableTarget::ModifyColumn(change)]
                    if single_modify && !has_ignored_subaction && allow_copy =>
                {
                    change.copy = true;
                }
                _ => return Err(self.err("ALGORITHM=COPY requires a single MODIFY COLUMN".into())),
            }
        }
        if has_ignored_subaction {
            // an ignored subaction might require a stronger lock than fillfactor does
            targets.retain(|target| !matches!(target, AlterTableTarget::SetFillFactor(_)));
        }
        Ok(targets)
    }

    fn at_alter_option(&self, word: &str) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(word))
    }

    fn parse_copy_algorithm(&mut self, duplicate: bool) -> Result<(), ParseError> {
        if duplicate {
            return Err(self.err("duplicate ALTER TABLE ALGORITHM".into()));
        }
        self.advance();
        if matches!(self.peek(), Token::Eq) {
            self.advance();
        }
        if !self.at_alter_option("copy") {
            return Err(self.err("expected ALTER TABLE ALGORITHM=COPY".into()));
        }
        self.advance();
        Ok(())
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

    /// Parse MODIFY or CHANGE and record whether the target has COPY-compatible syntax.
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
        let positioned = self.at_alter_option("first") || self.at_alter_option("after");
        let position = self.parse_column_position();
        Ok((
            AlterTableTarget::ModifyColumn(ModifyColumn {
                column,
                rename_to,
                definition,
                position,
                copy: false,
            }),
            !changing && !positioned && fks.is_empty(),
        ))
    }
}
