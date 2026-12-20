//! MySQL's SHOW statements and DESCRIBE.

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::{Token, keyword_text};
use crate::mysql_show::{MysqlShow, MysqlShowFilter, MysqlShown};
use crate::namespace::{PUBLIC, database_key};

impl Parser {
    pub(super) fn show_diagnostics_count(&mut self) -> Result<Statement, ParseError> {
        self.advance();
        if matches!(self.peek(), Token::Star) {
            self.advance();
        }
        if matches!(self.peek(), Token::RParen) {
            self.advance();
        }
        let name = match self.advance() {
            Token::Ident(w) if w.eq_ignore_ascii_case("warnings") => "count(*) warnings",
            Token::Ident(w) if w.eq_ignore_ascii_case("errors") => "count(*) errors",
            other => {
                return Err(self.err(alloc::format!(
                    "expected WARNINGS or ERRORS after SHOW COUNT(*), got {other:?}"
                )));
            }
        };
        Ok(Statement::ShowParameter(name.to_string()))
    }

    /// The keyword or name `n` tokens on, in lower case.
    pub(super) fn show_word(&self, n: usize) -> String {
        match self.tokens.get(self.pos + n) {
            Some(Token::Ident(s)) => s.to_ascii_lowercase(),
            Some(t) => keyword_text(t).unwrap_or_default().to_ascii_lowercase(),
            None => String::new(),
        }
    }

    fn in_or_from(&mut self) -> bool {
        let found = matches!(self.peek(), Token::From | Token::In);
        if found {
            self.advance();
        }
        found
    }

    /// `t`, `db.t` or `t FROM db`, as a relation's key.
    fn shown_table(&mut self) -> Result<String, ParseError> {
        let table = self.expect_relation_name()?;
        if self.in_or_from() {
            let db = self.expect_one_ident()?;
            let bare = crate::namespace::bare_of(&table);
            return Ok(database_key(&db, PUBLIC, bare));
        }
        Ok(table)
    }

    /// SHOW CREATE TABLE's `t` or MySQL's `db.t`, the name as written.
    pub(super) fn shown_create_table(&mut self) -> Result<String, ParseError> {
        if !self.mysql_dialect || !matches!(self.tokens.get(self.pos + 1), Some(Token::Dot)) {
            return self.written_ident();
        }
        let db = self.expect_one_ident()?;
        self.advance(); // .
        let name = self.written_ident()?;
        Ok(database_key(&db, PUBLIC, &name))
    }

    /// SHOW INDEX's table: under MySQL `t`, `db.t` or `t FROM db`.
    pub(super) fn shown_index_table(&mut self) -> Result<String, ParseError> {
        if self.mysql_dialect {
            return self.shown_table();
        }
        self.expect_ident_like()
    }

    pub(super) fn show_filter(&mut self) -> Result<Option<MysqlShowFilter>, ParseError> {
        Ok(match self.peek() {
            Token::Like => {
                self.advance();
                let Token::String(p) = self.advance() else {
                    return Err(self.err("expected LIKE's pattern".into()));
                };
                Some(MysqlShowFilter::Like(p))
            }
            Token::Where => {
                self.advance();
                Some(MysqlShowFilter::Where(Box::new(self.parse_expr(0)?)))
            }
            _ => None,
        })
    }

    /// A SHOW statement of MySQL's, at SHOW; `None` for one the PostgreSQL
    /// and the MySQL sessions share.
    pub(super) fn mysql_show(&mut self) -> Result<Option<Statement>, ParseError> {
        if let Some(s) = self.show_create_database()? {
            return Ok(Some(s));
        }
        if let Some(s) = self.show_table_status()? {
            return Ok(Some(s));
        }
        let full = self.show_word(1) == "full";
        let at = 1 + usize::from(full);
        let word = self.show_word(at);
        let databases = !full
            && matches!(word.as_str(), "databases" | "schemas")
            && matches!(self.tokens.get(self.pos + at + 1), Some(Token::Like));
        if !self.mysql_dialect
            || !(databases || matches!(word.as_str(), "columns" | "fields" | "tables" | "triggers"))
        {
            return Ok(None);
        }
        for _ in 0..=at {
            self.advance();
        }
        let what = if databases {
            MysqlShown::Databases
        } else if matches!(word.as_str(), "tables" | "triggers") {
            let database = self
                .in_or_from()
                .then(|| self.expect_one_ident())
                .transpose()?;
            if word == "tables" {
                MysqlShown::Tables(database)
            } else {
                MysqlShown::Triggers(database)
            }
        } else {
            if !self.in_or_from() {
                return Err(self.err("expected FROM".into()));
            }
            MysqlShown::Columns(self.shown_table()?)
        };
        let filter = self.show_filter()?;
        Ok(Some(Statement::MysqlShow(Box::new(MysqlShow {
            what,
            full,
            filter,
        }))))
    }

    fn show_create_database(&mut self) -> Result<Option<Statement>, ParseError> {
        if self.mysql_dialect && self.show_word(1) == "create" && self.show_word(2) == "trigger" {
            for _ in 0..3 {
                self.advance();
            }
            let what = MysqlShown::CreateTrigger(self.mysql_trigger_name()?);
            return Ok(Some(Statement::MysqlShow(Box::new(MysqlShow {
                what,
                full: false,
                filter: None,
            }))));
        }
        let named = matches!(self.show_word(2).as_str(), "database" | "schema");
        if !self.mysql_dialect || self.show_word(1) != "create" || !named {
            return Ok(None);
        }
        for _ in 0..3 {
            self.advance();
        }
        let if_not_exists = self.parse_if_not_exists();
        let what = MysqlShown::CreateDatabase {
            name: self.expect_one_ident()?,
            if_not_exists,
        };
        Ok(Some(Statement::MysqlShow(Box::new(MysqlShow {
            what,
            full: false,
            filter: None,
        }))))
    }

    /// `DESC t`, `DESCRIBE t col`, `EXPLAIN t 'pattern'`, at its first word.
    pub(super) fn mysql_describe(&mut self) -> Result<Option<Statement>, ParseError> {
        let verb = self.show_word(0);
        let named = match self.tokens.get(self.pos + 1) {
            Some(Token::QuotedIdent(_)) => true,
            Some(Token::Ident(s)) => !matches!(
                s.to_ascii_lowercase().as_str(),
                "analyze"
                    | "format"
                    | "extended"
                    | "partitions"
                    | "replace"
                    | "insert"
                    | "update"
                    | "delete"
                    | "with"
                    | "table"
            ),
            _ => false,
        };
        if !self.mysql_dialect
            || !named
            || !matches!(verb.as_str(), "desc" | "describe" | "explain")
        {
            return Ok(None);
        }
        self.advance();
        let table = self.expect_relation_name()?;
        let filter = self.any_word().map(MysqlShowFilter::Like);
        Ok(Some(Statement::MysqlShow(Box::new(MysqlShow {
            what: MysqlShown::Columns(table),
            full: false,
            filter,
        }))))
    }
}
