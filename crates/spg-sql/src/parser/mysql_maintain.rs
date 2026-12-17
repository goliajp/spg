//! MySQL's `CHECK`, `REPAIR`, `OPTIMIZE` and `CHECKSUM TABLE` and `FLUSH
//! TABLES`, as 9.7.4 reads them: TABLES stands for TABLE, CHECK and
//! CHECKSUM take no LOCAL, and the options follow the list.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{MaintainedRelation, MysqlTableOperation, Statement};
use crate::lexer::Token;

impl Parser {
    /// At the verb `verb`.
    pub(super) fn parse_mysql_maintenance(&mut self, verb: &str) -> Result<Statement, ParseError> {
        use MysqlTableOperation::{Check, Flush, Optimize, Repair};
        self.advance();
        if matches!(verb, "optimize" | "repair" | "flush")
            && (self.at_word("local") || self.at_word("no_write_to_binlog"))
        {
            self.advance();
        }
        match self.peek() {
            Token::Tables => drop(self.advance()),
            Token::Table if verb != "flush" => drop(self.advance()),
            _ => return Err(self.unexpected()),
        }
        if verb == "flush" && matches!(self.peek(), Token::Eof | Token::Semicolon) {
            return Ok(Statement::MysqlMaintain(Flush, Vec::new()));
        }
        let tables = self.mysql_maintained_tables()?;
        Ok(match verb {
            "checksum" => {
                let quick = self.at_word("quick");
                if quick || self.at_word("extended") {
                    self.advance();
                }
                Statement::MysqlChecksum { tables, quick }
            }
            "check" => {
                self.mysql_check_options()?;
                Statement::MysqlMaintain(Check, tables)
            }
            "repair" => {
                while ["quick", "extended", "use_frm"]
                    .iter()
                    .any(|w| self.at_word(w))
                {
                    self.advance();
                }
                Statement::MysqlMaintain(Repair, tables)
            }
            "optimize" => Statement::MysqlMaintain(Optimize, tables),
            _ => Statement::MysqlMaintain(Flush, tables),
        })
    }

    /// CHECK's options, any number in any order: SPG has the one check.
    fn mysql_check_options(&mut self) -> Result<(), ParseError> {
        const WORDS: [&str; 5] = ["quick", "fast", "medium", "extended", "changed"];
        loop {
            if matches!(self.peek(), Token::For) {
                self.advance();
                if !self.at_word("upgrade") {
                    return Err(self.unexpected());
                }
            } else if !WORDS.iter().any(|w| self.at_word(w)) {
                return Ok(());
            }
            self.advance();
        }
    }

    fn mysql_maintained_tables(&mut self) -> Result<Vec<MaintainedRelation>, ParseError> {
        let mut tables = Vec::new();
        loop {
            tables.push(MaintainedRelation {
                name: self.expect_relation_name()?,
                columns: Vec::new(),
            });
            if !matches!(self.peek(), Token::Comma) {
                return Ok(tables);
            }
            self.advance();
        }
    }

    fn unexpected(&self) -> ParseError {
        self.err_at(self.pos, String::from("unexpected token"))
    }
}
