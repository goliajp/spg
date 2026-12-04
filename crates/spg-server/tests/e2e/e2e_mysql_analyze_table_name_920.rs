//! 9.2.0 — MySQL 9.7.4 answers `ANALYZE TABLE` with one verdict per
//! written name, labelled `db.name`: in a created database too, and for a
//! temporary table its own name. SPG labelled the table with its storage
//! key (`db.db<NUL>public<NUL>zz_a`, a session prefix for a temporary
//! one). A missing table, a view and an unknown database are verdict
//! rows, not an error, and the other names are still analysed;
//! `LOCAL` / `NO_WRITE_TO_BINLOG` are accepted.

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

fn verdicts(rows: Vec<Vec<Option<String>>>) -> Vec<String> {
    rows.into_iter()
        .map(|r| {
            let cells: Vec<String> = r.into_iter().map(|c| c.unwrap()).collect();
            cells.join("|")
        })
        .collect()
}

#[test]
fn analyze_table_names_the_table_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create database ad",
        "use ad",
        "create table zz_b (a int)",
        "create table zz_a (a int)",
        "create temporary table zz_t (a int)",
        "create view zz_v as select a from zz_a",
        "create database ao",
        "create table ao.zz_o (a int)",
    ] {
        exec_ok(&mut s, sql);
    }
    let ok = |t: &str| format!("{t}|analyze|status|OK");
    let missing = |t: &str| {
        [
            format!("{t}|analyze|Error|Table '{t}' doesn't exist"),
            format!("{t}|analyze|status|Operation failed"),
        ]
    };
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("analyze table zz_a", vec![ok("ad.zz_a")]),
        ("analyze table zz_nosuch", missing("ad.zz_nosuch").to_vec()),
        (
            "analyze table zz_a, zz_b",
            vec![ok("ad.zz_a"), ok("ad.zz_b")],
        ),
        ("analyze table zz_t", vec![ok("ad.zz_t")]),
        (
            "analyze table zz_a, zz_nosuch, zz_t",
            [
                vec![ok("ad.zz_a")],
                missing("ad.zz_nosuch").to_vec(),
                vec![ok("ad.zz_t")],
            ]
            .concat(),
        ),
        ("analyze table ad.zz_b", vec![ok("ad.zz_b")]),
        ("analyze table ao.zz_o", vec![ok("ao.zz_o")]),
        (
            "analyze table ao.zz_nosuch",
            missing("ao.zz_nosuch").to_vec(),
        ),
        (
            "analyze table nosuchdb.zz_a",
            vec![
                "nosuchdb.zz_a|analyze|Error|Unknown database 'nosuchdb'".into(),
                "nosuchdb.zz_a|analyze|error|Corrupt".into(),
            ],
        ),
        (
            "analyze table zz_v",
            vec![
                "ad.zz_v|analyze|Error|'ad.zz_v' is not BASE TABLE".into(),
                "ad.zz_v|analyze|status|Operation failed".into(),
            ],
        ),
        ("analyze local table zz_a", vec![ok("ad.zz_a")]),
        ("analyze no_write_to_binlog table zz_b", vec![ok("ad.zz_b")]),
    ];
    for (sql, want) in cases {
        assert_eq!(verdicts(query_rows(&mut s, sql)), want, "{sql}");
    }
}
