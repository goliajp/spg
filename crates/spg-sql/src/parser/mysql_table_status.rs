//! `SHOW TABLE STATUS [LIKE 'p' | WHERE e]` of the current database: its
//! `information_schema.TABLES` under the statement's own column names, as
//! MySQL runs it. A session on no database is shown `spg`'s, as SHOW TABLES
//! shows it.

use alloc::boxed::Box;
use alloc::string::ToString;

use super::{ParseError, Parser};
use crate::ast::{ColumnName, Expr, Literal, Statement};
use crate::lexer::Token;
use crate::mysql_show::MysqlShowFilter;

const ROWS: &str = "SELECT * FROM (SELECT table_name AS \"Name\", engine AS \"Engine\", \
    version AS \"Version\", row_format AS \"Row_format\", table_rows AS \"Rows\", \
    avg_row_length AS \"Avg_row_length\", data_length AS \"Data_length\", \
    max_data_length AS \"Max_data_length\", index_length AS \"Index_length\", \
    data_free AS \"Data_free\", auto_increment AS \"Auto_increment\", \
    create_time AS \"Create_time\", update_time AS \"Update_time\", \
    check_time AS \"Check_time\", table_collation AS \"Collation\", checksum AS \"Checksum\", \
    create_options AS \"Create_options\", table_comment AS \"Comment\" \
    FROM information_schema.tables WHERE table_schema = coalesce(database(), 'spg') \
    ORDER BY table_name) AS \"TABLES\"";

impl Parser {
    /// At SHOW; `None` for another statement and for `FROM db`.
    pub(super) fn show_table_status(&mut self) -> Result<Option<Statement>, ParseError> {
        let status = self.mysql_dialect
            && self.show_word(1) == "table"
            && self.show_word(2) == "status"
            && !matches!(self.tokens.get(self.pos + 3), Some(Token::From | Token::In));
        if !status {
            return Ok(None);
        }
        for _ in 0..3 {
            self.advance();
        }
        let filter = self.show_filter()?;
        let mut shown = super::parse_statement(ROWS)?;
        if let Statement::Select(s) = &mut shown {
            s.where_ = filter.map(|f| match f {
                MysqlShowFilter::Where(e) => *e,
                MysqlShowFilter::Like(p) => Expr::Like {
                    expr: Box::new(Expr::Column(ColumnName::bare("Name".to_string()))),
                    pattern: Box::new(Expr::Literal(Literal::String(p))),
                    negated: false,
                    case_insensitive: false,
                },
            });
        }
        Ok(Some(shown))
    }
}
