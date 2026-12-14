use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, Statement};
use spg_sql::lexer::Dialect;
use spg_sql::mysql_column::{MysqlColumn, MysqlLobSize};
use spg_storage::{ColumnSchema, DataType, MysqlBinary};

use super::{Ctx, Outcome, shape};

fn columns() -> Vec<ColumnSchema> {
    let binary = |name: &str, len, fixed| ColumnSchema {
        mysql_binary: Some(MysqlBinary { len, fixed }),
        ..ColumnSchema::new(name, DataType::Bytes, true)
    };
    let lob = |name: &str, ty, size| ColumnSchema {
        mysql: Some(Box::new(MysqlColumn {
            size: Some(size),
            ..MysqlColumn::default()
        })),
        ..ColumnSchema::new(name, ty, true)
    };
    let zerofill = ColumnSchema {
        mysql: Some(Box::new(MysqlColumn {
            zerofill: Some(5),
            ..MysqlColumn::default()
        })),
        ..ColumnSchema::new("z", DataType::Int, true)
    };
    let latin1 = ColumnSchema {
        collation_name: Some("latin1_swedish_ci".to_string()),
        ..ColumnSchema::new("l", DataType::Varchar(20), true)
    };
    alloc::vec![
        ColumnSchema::new("v", DataType::Varchar(9), true),
        latin1,
        binary("vb", 9, false),
        binary("b4", 4, true),
        lob("bl", DataType::Bytes, MysqlLobSize::Plain),
        lob("tx", DataType::Text, MysqlLobSize::Plain),
        lob("lb", DataType::Bytes, MysqlLobSize::Long),
        ColumnSchema::new("n", DataType::Int, true),
        zerofill,
    ]
}

fn mysql() -> Dialect {
    Dialect {
        backslash_escapes: true,
        double_quoted_identifiers: false,
        speaks_mysql: true,
        older_release: false,
    }
}

fn item(stmt: &Statement) -> Expr {
    let Statement::Select(s) = stmt else {
        panic!("not a select");
    };
    let Some(SelectItem::Expr { expr, .. }) = s.items.first() else {
        panic!("no item");
    };
    expr.clone()
}

/// The answer for `expr` as a MySQL session parses it and as a view's
/// stored body reads it back, which must agree.
fn answer(expr: &str) -> Option<String> {
    let sql = alloc::format!("SELECT {expr} AS a FROM t");
    let parsed = spg_sql::parser::parse_statement_with(&sql, mysql()).expect("parses");
    let stored = spg_sql::parser::parse_stored_statement(&alloc::format!("{parsed}"))
        .expect("stored form parses");
    let cols = columns();
    let say = |e: &Expr| {
        let Expr::FunctionCall { name, args, .. } = e else {
            panic!("not a call: {e:?}");
        };
        let column = |c: &ColumnName| crate::describe::columns::column(&cols, c);
        let cx = Ctx {
            connection: crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION,
            column: &column,
        };
        shape(name, args, &cx).map(|s| match s.outcome {
            Outcome::Char { collation, chars } => alloc::format!("char {collation} {chars}"),
            Outcome::Binary { bytes } => alloc::format!("binary {bytes}"),
            Outcome::Mismatch { first, other } => alloc::format!("3995 {first} {other}"),
        })
    };
    let (a, b) = (item(&parsed), item(&stored));
    let (x, y) = (say(&a), say(&b));
    assert_eq!(x, y, "{expr}: {a:?} / {b:?}");
    x
}

#[test]
fn regexp_shape_answers_both_parses_alike() {
    for (expr, want) in [
        ("regexp_substr(v, 'b')", Some("char utf8mb4_0900_ai_ci 9")),
        ("regexp_substr(l, 'b')", Some("char latin1_swedish_ci 20")),
        (
            "regexp_substr(tx, 'b')",
            Some("char utf8mb4_0900_ai_ci 262140"),
        ),
        ("regexp_substr(b4, 'b')", Some("binary 4")),
        ("regexp_substr(bl, 'b')", Some("binary 65535")),
        ("regexp_substr(n, X'62')", Some("binary 11")),
        ("regexp_substr(n, NULL)", Some("char latin1_swedish_ci 11")),
        ("regexp_substr('abc', b4)", Some("binary 12")),
        ("regexp_substr(NULL, NULL)", Some("binary 0")),
        ("regexp_substr(x'62', X'62')", Some("binary 1")),
        ("regexp_substr(UNHEX('62'), X'62')", Some("binary 4")),
        ("regexp_substr(CAST(v AS BINARY), X'62')", Some("binary 36")),
        (
            "regexp_substr(CONCAT(v, 'x'), 'b')",
            Some("char utf8mb4_0900_ai_ci 10"),
        ),
        (
            "regexp_substr(CONCAT(n, 'x'), 'b')",
            Some("char utf8mb4_0900_ai_ci 12"),
        ),
        ("regexp_substr(CONCAT(vb, 'x'), X'62')", Some("binary 13")),
        (
            "regexp_substr(UPPER(v), 'b')",
            Some("char utf8mb4_0900_ai_ci 9"),
        ),
        (
            "regexp_substr(regexp_substr(v, 'b'), 'b')",
            Some("char utf8mb4_0900_ai_ci 9"),
        ),
        (
            "regexp_substr(v, X'62')",
            Some("3995 utf8mb4_0900_ai_ci binary"),
        ),
        (
            "regexp_substr(l, X'62')",
            Some("3995 latin1_swedish_ci binary"),
        ),
        (
            "regexp_replace(v, 'b', 'X')",
            Some("char utf8mb4_0900_ai_ci 16777216"),
        ),
        ("regexp_replace(v, b4, 'X')", Some("binary 16777216")),
        (
            "regexp_replace(b4, 'b', 'X')",
            Some("3995 binary utf8mb4_0900_ai_ci"),
        ),
        (
            "regexp_replace(NULL, X'62', 'X')",
            Some("3995 binary utf8mb4_0900_ai_ci"),
        ),
        ("regexp_replace(v, b4, X'58')", Some("3995 binary binary")),
        (
            "regexp_replace(v, 'b', X'58')",
            Some("3995 utf8mb4_0900_ai_ci binary"),
        ),
        ("regexp_replace(n, X'62', X'58')", Some("binary 16777216")),
        ("regexp_replace(vb, X'62', X'58')", Some("binary 16777216")),
        // not measured, or not classed
        ("regexp_substr(CONCAT(v, NULL), 'b')", None),
        ("regexp_substr(CONCAT(l, 'x'), 'b')", None),
        ("regexp_substr(LOWER(l), 'b')", None),
        ("regexp_substr(lb, 'b')", None),
        ("regexp_substr(z, '7')", None),
        ("regexp_substr(n + 0, X'62')", None),
        ("regexp_substr(12, X'62')", None),
        ("regexp_substr(v, n)", None),
        ("regexp_substr(v, v)", None),
        ("regexp_replace(v, 'b', vb)", None),
        ("regexp_substr('b' COLLATE utf8mb4_bin, 'b')", None),
        ("regexp_like(v, 'b')", None),
    ] {
        assert_eq!(answer(expr).as_deref(), want, "{expr}");
    }
}

/// A cast the user writes is never an integer column, whatever it names.
#[test]
fn regexp_shape_takes_no_written_cast_for_an_integer_column() {
    for expr in [
        "regexp_substr(CAST(n AS CHAR), X'62')",
        "regexp_substr(CAST(n AS VARCHAR), X'62')",
        "regexp_substr(CAST(n AS `Varchar`), X'62')",
    ] {
        assert_eq!(answer(expr), None, "{expr}");
    }
}
