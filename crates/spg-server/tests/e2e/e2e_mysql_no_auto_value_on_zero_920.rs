use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, query_scalar, spawn};

#[test]
fn the_dump_mode_stores_zero_without_generating_an_id() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)",
        "SET sql_mode = 'STRICT_TRANS_TABLES,no_auto_value_on_zero'",
        "INSERT INTO t VALUES (0, 1), (5, 2)",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(query_scalar(&mut s, "SELECT last_insert_id()"), "0");
    for sql in [
        "INSERT INTO t (id, v) VALUES (NULL, 3)",
        "INSERT INTO t (v) VALUES (4)",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(
        query_rows(&mut s, "SELECT id FROM t ORDER BY id"),
        ["0", "5", "6", "7"].map(|v| vec![Some(v.into())])
    );
    assert_eq!(query_scalar(&mut s, "SELECT last_insert_id()"), "7");
}

#[test]
fn an_explicit_default_and_a_permuted_zero_do_not_advance_the_counter() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "SET sql_mode = 'NO_AUTO_VALUE_ON_ZERO'");
    for sql in [
        "INSERT INTO t VALUES (DEFAULT, 11)",
        "INSERT INTO t (v, id) VALUES (11, DEFAULT)",
        "INSERT INTO t (v, id) VALUES (11, '0')",
        "INSERT INTO t SELECT 0, 11",
    ] {
        exec_ok(
            &mut s,
            "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)",
        );
        exec_ok(&mut s, sql);
        assert_eq!(query_scalar(&mut s, "SELECT id FROM t"), "0", "{sql}");

        let mut other = auth_open_mode(&addr);
        exec_ok(&mut other, "INSERT INTO t VALUES (0, 22)");
        assert_eq!(
            query_scalar(&mut other, "SELECT id FROM t WHERE v = 22"),
            "1"
        );
        exec_ok(&mut s, "DROP TABLE t");
    }
}
