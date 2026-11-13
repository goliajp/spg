//! `ALTER {VIEW | MATERIALIZED VIEW | FUNCTION} <name> …` in a form SPG does
//! not perform. The object must still exist and only its owner may run the
//! statement, as on PostgreSQL, so the name is kept and the rest skipped.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// After `ALTER <word>`. `None` for `ALTER MATERIALIZED VIEW ALL IN
    /// TABLESPACE …`, which names no one relation.
    pub(super) fn parse_alter_other(
        &mut self,
        word: &str,
    ) -> Result<Option<Statement>, ParseError> {
        let kind = match word {
            "view" => AlterObjectKind::View,
            "function" => AlterObjectKind::Function,
            _ => {
                self.expect_keyword_ident("view")?;
                AlterObjectKind::MaterializedView
            }
        };
        if matches!(self.peek(), Token::All) {
            return Ok(None);
        }
        let function = matches!(kind, AlterObjectKind::Function);
        let if_exists = !function && self.parse_if_exists();
        let name = if function {
            self.expect_routine_name()?
        } else {
            self.expect_relation_name()?
        };
        let args = if function && matches!(self.peek(), Token::LParen) {
            Some(self.parse_function_signature_types()?)
        } else {
            None
        };
        if let Some(schema) = self.set_schema_target()? {
            return Ok(Some(set_schema(kind, name, args, schema, if_exists)));
        }
        if matches!(kind, AlterObjectKind::View)
            && let Some(alter) = self.parse_alter_view_options(&name, if_exists)?
        {
            return Ok(Some(alter));
        }
        // ALTER VIEW takes ALTER TABLE's subcommands: a column's default,
        // and the rest, which refuse a view
        if matches!(kind, AlterObjectKind::View) {
            let mut targets = self.parse_alter_table_subaction()?;
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                targets.extend(self.parse_alter_table_subaction()?);
            }
            let only = false;
            return Ok(Some(Statement::AlterTable(
                crate::ast::AlterTableStatement {
                    name,
                    if_exists,
                    only,
                    targets,
                    view: true,
                },
            )));
        }
        let actions = if function {
            self.parse_routine_actions()?
        } else {
            alloc::vec::Vec::new()
        };
        self.consume_until_statement_boundary();
        Ok(Some(Statement::AlterObjectOther {
            kind,
            name,
            args,
            if_exists,
            actions,
        }))
    }

    /// `SET SCHEMA <schema>` next: the move of `name` there.
    pub(super) fn parse_set_schema(
        &mut self,
        kind: AlterObjectKind,
        name: &str,
        if_exists: bool,
    ) -> Result<Option<Statement>, ParseError> {
        let target = self.set_schema_target()?;
        let name = String::from(name);
        Ok(target.map(|schema| set_schema(kind, name, None, schema, if_exists)))
    }

    /// `SET SCHEMA <schema>` next (not `SET <option>`): the schema.
    fn set_schema_target(&mut self) -> Result<Option<String>, ParseError> {
        let schema_next = matches!(self.tokens.get(self.pos + 1),
            Some(Token::Ident(s)) if s.eq_ignore_ascii_case("schema"));
        if !(self.peek_keyword_ident("set") && schema_next) {
            return Ok(None);
        }
        self.advance();
        self.advance();
        self.expect_ident_like().map(Some)
    }
}

fn set_schema(
    kind: AlterObjectKind,
    name: String,
    args: Option<alloc::vec::Vec<String>>,
    schema: String,
    if_exists: bool,
) -> Statement {
    Statement::AlterObjectSetSchema {
        kind,
        name,
        args,
        schema,
        if_exists,
    }
}

impl Parser {
    /// `ALTER DATABASE <d> OWNER TO <role>` or `… RENAME TO <name>`, the
    /// cursor at the name; `None` (nothing consumed) for any other form.
    pub(super) fn parse_alter_database_owner(&mut self) -> Option<Result<Statement, ParseError>> {
        let word = |w: &str| matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(x)) if x.eq_ignore_ascii_case(w));
        let (owner, rename) = (word("owner"), word("rename"));
        if rename && matches!(self.tokens.get(self.pos + 2), Some(Token::To)) {
            return Some((|| {
                let name = self.expect_ident_like()?;
                let new_name = self.parse_rename_to_name()?;
                Ok(Statement::AlterObjectRename {
                    if_exists: false,
                    kind: AlterObjectKind::Database,
                    name,
                    args: None,
                    new_name,
                })
            })());
        }
        if !(owner && matches!(self.tokens.get(self.pos + 2), Some(Token::To))) {
            return None;
        }
        Some((|| {
            let name = self.expect_ident_like()?;
            self.advance(); // OWNER
            self.advance(); // TO
            let role = self.parse_role_spec()?;
            Ok(Statement::AlterObjectOwner {
                if_exists: false,
                kind: AlterObjectKind::Database,
                name,
                args: None,
                role,
            })
        })())
    }

    /// `ALTER {TRIGGER | RULE} name ON table RENAME TO new_name`, after the
    /// object keyword.
    pub(super) fn parse_alter_rename_on_table(
        &mut self,
        rule: bool,
    ) -> Result<Statement, ParseError> {
        let name = self.expect_ident_like()?;
        if !matches!(self.peek(), Token::On) {
            return Err(self.err(alloc::format!("expected ON, got {:?}", self.peek())));
        }
        self.advance();
        let table = self.expect_relation_name()?;
        self.expect_keyword_ident("rename")?;
        if !matches!(self.peek(), Token::To) {
            return Err(self.err(alloc::format!("expected TO, got {:?}", self.peek())));
        }
        self.advance();
        let new_name = self.expect_ident_like()?;
        Ok(if rule {
            Statement::RenameRule {
                name,
                table,
                new_name,
            }
        } else {
            Statement::RenameTrigger {
                name,
                table,
                new_name,
            }
        })
    }
}
