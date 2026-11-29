//! A MySQL table-level UNIQUE key keeps each column's prefix length, and
//! the statement it displays as reads back to the same key.

use spg_sql::ast::{Statement, TableConstraint};
use spg_sql::lexer::Dialect;
use spg_sql::parser::parse_statement_with;

const MYSQL: Dialect = Dialect {
    backslash_escapes: true,
    double_quoted_identifiers: false,
    speaks_mysql: true,
};

fn prefixes(stmt: &Statement) -> Vec<Option<u32>> {
    let Statement::CreateTable(t) = stmt else {
        panic!("{stmt:?}");
    };
    match &t.table_constraints[..] {
        [TableConstraint::Unique { prefix_lengths, .. }] => prefix_lengths.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_unique_key_keeps_its_prefixes_through_display() {
    let sql = "CREATE TABLE k (a varchar(10), b int, CONSTRAINT c UNIQUE (b, a(3)))";
    let stmt = parse_statement_with(sql, MYSQL).unwrap();
    assert_eq!(prefixes(&stmt), [None, Some(3)]);
    let again = parse_statement_with(&stmt.to_string(), MYSQL).unwrap();
    assert_eq!(again, stmt);
}

#[test]
fn a_key_parts_desc_reads_back_through_display() {
    for sql in [
        "CREATE TABLE d (a int, b varchar(10), KEY k1 (a DESC, b(3)), UNIQUE KEY u1 (b DESC))",
        "CREATE TABLE d (a int, b int, UNIQUE (a DESC, b))",
    ] {
        let stmt = parse_statement_with(sql, MYSQL).unwrap();
        assert!(stmt.to_string().contains(" DESC"), "{stmt}");
        let again = parse_statement_with(&stmt.to_string(), MYSQL).unwrap();
        assert_eq!(again, stmt, "{sql}");
    }
}
