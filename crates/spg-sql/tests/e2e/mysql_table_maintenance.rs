//! MySQL's table maintenance statements print as they read back, and are
//! statements of MySQL's alone.

use spg_sql::ast::Statement;
use spg_sql::lexer::Dialect;
use spg_sql::parser::{parse_statement, parse_statement_with};

const MYSQL: Dialect = Dialect {
    backslash_escapes: true,
    double_quoted_identifiers: false,
    speaks_mysql: true,
    older_release: false,
};

#[test]
fn a_maintenance_statement_prints_as_it_reads_back() {
    for (sql, printed) in [
        ("check tables a, b quick for upgrade", "CHECK TABLE a, b"),
        ("repair local table a use_frm", "REPAIR TABLE a"),
        ("optimize no_write_to_binlog tables a", "OPTIMIZE TABLE a"),
        ("checksum table a, b quick", "CHECKSUM TABLE a, b QUICK"),
        ("checksum tables a extended", "CHECKSUM TABLE a"),
        ("flush local tables", "FLUSH TABLES"),
    ] {
        let stmt = parse_statement_with(sql, MYSQL).unwrap();
        assert_eq!(stmt.to_string(), printed);
        assert_eq!(parse_statement_with(printed, MYSQL).unwrap(), stmt);
    }
}

#[test]
fn only_checksum_reads_and_neither_is_a_statement_of_postgresql() {
    for (sql, reads, commits) in [
        ("CHECKSUM TABLE a", true, false),
        ("CHECK TABLE a", false, true),
        ("REPAIR TABLE a", false, true),
    ] {
        let stmt: Statement = parse_statement_with(sql, MYSQL).unwrap();
        assert_eq!(stmt.is_readonly(), reads, "{sql}");
        assert_eq!(stmt.mysql_implicit_commit(), commits, "{sql}");
    }
    for sql in ["CHECKSUM TABLE a", "REPAIR TABLE a", "ANALYZE TABLES a"] {
        assert!(parse_statement(sql).is_err(), "{sql}");
    }
    // a dump's CHECK and OPTIMIZE are skipped, not run
    for sql in ["CHECK TABLE a", "OPTIMIZE TABLE a"] {
        let stmt = parse_statement(sql);
        assert!(matches!(stmt, Ok(Statement::Empty)), "{sql}: {stmt:?}");
    }
}
