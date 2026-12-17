//! 9.2.0 — ANALYZE TABLE of a name that is no table answers two rows on
//! MySQL 9.7.4, not error 1146, in a result set whose columns are strings;
//! and SHOW COLUMNS of a temporary table writes the word NULL where a
//! column has no Extra (a string: `IS NULL` finds none) and leaves
//! DEFAULT_GENERATED out, which a table of the data dictionary shows.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn analyze_of_a_missing_table_answers_two_string_rows() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE DATABASE am");
    exec_ok(&mut s, "USE am");
    let row = |label: &str, kind: &str, text: &str| {
        [label, "analyze", kind, text]
            .map(|c| Some(c.to_string()))
            .to_vec()
    };
    for sql in [
        "ANALYZE TABLE nosuch",
        "ANALYZE TABLES am.nosuch",
        "ANALYZE LOCAL TABLE nosuch",
        "ANALYZE NO_WRITE_TO_BINLOG TABLES nosuch",
    ] {
        assert_eq!(
            query_rows(&mut s, sql),
            [
                row("am.nosuch", "Error", "Table 'am.nosuch' doesn't exist"),
                row("am.nosuch", "status", "Operation failed"),
            ],
            "{sql}"
        );
    }
    assert_eq!(
        query_rows(&mut s, "ANALYZE TABLE nodb.t"),
        [
            row("nodb.t", "Error", "Unknown database 'nodb'"),
            row("nodb.t", "error", "Corrupt"),
        ]
    );
    // the missing table is no condition of the statement's
    assert_eq!(
        query_rows(&mut s, "SHOW WARNINGS"),
        Vec::<Vec<Option<String>>>::new()
    );
    assert_eq!(
        defs(&mut s, "ANALYZE TABLE nosuch"),
        [
            ("Table".to_string(), 45, 512, 0xfd, 0, 31),
            ("Op".to_string(), 45, 40, 0xfd, 0, 31),
            ("Msg_type".to_string(), 45, 40, 0xfd, 0, 31),
            ("Msg_text".to_string(), 45, 1_572_864, 0xfa, 0, 31),
        ]
    );
}

#[test]
fn show_columns_of_a_temporary_table_writes_null_for_no_extra() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    let columns = "(id INT AUTO_INCREMENT PRIMARY KEY, plain INT, g INT AS (plain + 1) STORED, \
                   made INT DEFAULT (1 + 1), d DATETIME DEFAULT CURRENT_TIMESTAMP, \
                   u DATETIME DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP, \
                   h INT INVISIBLE)";
    exec_ok(&mut s, &format!("CREATE TEMPORARY TABLE tmp {columns}"));
    exec_ok(&mut s, &format!("CREATE TABLE kept {columns}"));
    let temporary = [
        "auto_increment",
        "NULL",
        "STORED GENERATED",
        "NULL",
        "NULL",
        "on update CURRENT_TIMESTAMP",
        "INVISIBLE",
    ];
    let kept = [
        "auto_increment",
        "",
        "STORED GENERATED",
        "DEFAULT_GENERATED",
        "DEFAULT_GENERATED",
        "DEFAULT_GENERATED on update CURRENT_TIMESTAMP",
        "INVISIBLE",
    ];
    for (sql, at, extras) in [
        ("SHOW COLUMNS FROM tmp", 5, temporary),
        ("DESC tmp", 5, temporary),
        ("SHOW FULL COLUMNS FROM tmp", 6, temporary),
        ("SHOW COLUMNS FROM kept", 5, kept),
    ] {
        let rows = query_rows(&mut s, sql);
        let shown: Vec<_> = rows.iter().map(|r| r[at].as_deref().unwrap()).collect();
        assert_eq!(shown, extras, "{sql}");
    }
    let sql = "SHOW COLUMNS FROM tmp WHERE Extra = 'NULL'";
    assert_eq!(query_rows(&mut s, sql).len(), 3);
    let sql = "SHOW COLUMNS FROM tmp WHERE Extra IS NULL";
    assert_eq!(query_rows(&mut s, sql).len(), 0);
}
