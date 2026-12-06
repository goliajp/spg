use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    auth_open_mode, exec_ok, query_scalar, read_packet, read_rows, send_query, spawn,
};

fn table_result(s: &mut TcpStream, sql: &str) -> Vec<Vec<Option<String>>> {
    send_query(s, sql);
    let (_, header) = read_packet(s);
    assert_eq!(header, [4], "column count for {sql}");
    read_rows(s, &header)
}

#[test]
fn mysql_lock_tables_commits_the_open_transaction() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE admin_t (i INT)",
        "START TRANSACTION",
        "INSERT INTO admin_t VALUES (1)",
        "LOCK TABLES admin_t WRITE",
        "UNLOCK TABLES",
        "ROLLBACK",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(query_scalar(&mut s, "SELECT i FROM admin_t"), "1");
}

#[test]
fn mysql_table_maintenance_reports_its_result_and_commits() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE admin_t (i INT)");
    let status = |op: &str, level: &str, message: &str| {
        ["spg.admin_t", op, level, message]
            .map(|value| Some(value.to_owned()))
            .to_vec()
    };

    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "INSERT INTO admin_t VALUES (1)");
    assert_eq!(
        table_result(&mut s, "OPTIMIZE TABLE admin_t"),
        [
            status(
                "optimize",
                "note",
                "Table does not support optimize, doing recreate + analyze instead"
            ),
            status("optimize", "status", "OK"),
        ],
    );
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM admin_t"), "1");

    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "INSERT INTO admin_t VALUES (2)");
    assert_eq!(
        table_result(&mut s, "CHECK TABLE admin_t"),
        [status("check", "status", "OK")],
    );
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM admin_t"), "2");

    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "INSERT INTO admin_t VALUES (3)");
    exec_ok(&mut s, "FLUSH TABLES");
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM admin_t"), "3");
}
