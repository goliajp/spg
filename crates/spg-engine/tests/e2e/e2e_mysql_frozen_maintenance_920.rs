//! 9.2.0 — CHECKSUM and CHECK TABLE over rows a freeze moved to a cold
//! segment: the checksum is the one MySQL 9.7.4 gives the same rows, before
//! the freeze, after it and from another database; and a frozen row its
//! segment no longer gives back, which a SELECT leaves out, is `Corrupt`.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// `t` of six rows, and its checksum on MySQL 9.7.4.
fn table() -> (Engine, &'static str) {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    assert!(e.name_home_database("spg"));
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(10), d DATE)",
        "INSERT INTO t VALUES (1,'a','0000-00-00'),(2,'b','2026-12-17'),(3,NULL,NULL),\
         (4,'d','0000-00-00'),(5,'e','1999-12-31'),(6,'f','2000-01-01')",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    (e, "spg.t|1442580516")
}

fn freeze(e: &mut Engine, n: usize) -> u32 {
    let index = e.catalog().get("t").unwrap().indices()[0].name.clone();
    let report = e.freeze_oldest_to_cold("t", &index, n).unwrap();
    assert_eq!(report.frozen_rows, n);
    report.segment_id
}

#[test]
fn a_freeze_does_not_change_a_checksum() {
    let (mut e, sum) = table();
    assert_eq!(rows(&mut e, "CHECKSUM TABLE t"), [sum]);
    for _ in 0..2 {
        freeze(&mut e, 2);
        assert_eq!(rows(&mut e, "CHECKSUM TABLE t"), [sum]);
    }
    for sql in ["CREATE DATABASE ld", "USE ld", "CREATE TABLE t (v INT)"] {
        e.execute(sql).unwrap();
    }
    assert_eq!(rows(&mut e, "CHECKSUM TABLE spg.t"), [sum]);
}

#[test]
fn check_reports_a_frozen_row_it_cannot_read() {
    let (mut e, _) = table();
    freeze(&mut e, 2);
    let lost = freeze(&mut e, 3);
    e.execute("CREATE DATABASE ld").unwrap();
    let verdict = ["spg.t|check|status|OK"];
    assert_eq!(rows(&mut e, "CHECK TABLE t"), verdict);
    let mut catalog = e.catalog().clone();
    catalog.tombstone_segment(lost).unwrap();
    e.replace_catalog(catalog);
    assert_eq!(
        rows(&mut e, "SELECT id FROM t ORDER BY id"),
        ["1", "2", "6"]
    );
    let corrupt = [
        "spg.t|check|Error|3 frozen rows cannot be read",
        "spg.t|check|error|Corrupt",
    ];
    assert_eq!(rows(&mut e, "CHECK TABLE t"), corrupt);
    e.execute("USE ld").unwrap();
    assert_eq!(rows(&mut e, "CHECK TABLE spg.t"), corrupt);
}
