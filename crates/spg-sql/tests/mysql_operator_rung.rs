//! MySQL keeps its own operator rungs where PostgreSQL's generic-operator
//! rung would regroup a MySQL statement: `->` and `->>` follow a column and
//! read their path before `+`, and `~` binds tighter than any binary operator.

use spg_sql::ast::{BinOp, Expr, SelectItem, Statement, UnOp};
use spg_sql::lexer::Dialect;
use spg_sql::parser::parse_statement_with;

const MYSQL: Dialect = Dialect {
    backslash_escapes: true,
    double_quoted_identifiers: false,
    speaks_mysql: true,
    older_release: false,
};

/// The one projected expression of `SELECT <expr> FROM t`.
fn projected(sql: &str) -> Expr {
    let Ok(Statement::Select(s)) = parse_statement_with(sql, MYSQL) else {
        panic!("{sql}: not a SELECT");
    };
    match s.items.into_iter().next() {
        Some(SelectItem::Expr { expr, .. }) => expr,
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn mysql_reads_a_json_path_before_arithmetic() {
    for (sql, op) in [
        ("SELECT c->'$.a' + 1 FROM t", BinOp::JsonGet),
        ("SELECT c->>'$.a' + 1 FROM t", BinOp::JsonGetText),
    ] {
        match projected(sql) {
            Expr::Binary {
                op: BinOp::Add,
                lhs,
                ..
            } => assert!(
                matches!(*lhs, Expr::Binary { op: o, .. } if o == op),
                "{sql}: {lhs:?}"
            ),
            e => panic!("{sql}: {e:?}"),
        }
    }
}

#[test]
fn mysql_binds_bitwise_not_tighter_than_addition() {
    match projected("SELECT ~1 + 1 FROM t") {
        Expr::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(
            matches!(
                *lhs,
                Expr::Unary {
                    op: UnOp::BitNot,
                    ..
                }
            ),
            "{lhs:?}"
        ),
        e => panic!("{e:?}"),
    }
}
