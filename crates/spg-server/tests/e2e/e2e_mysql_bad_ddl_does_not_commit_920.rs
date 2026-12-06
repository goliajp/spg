use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_parts, exec_ok, query_scalar, read_packet, send_query, spawn,
};

#[test]
fn unknown_column_type_does_not_commit() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE ledger (a INT)");
    exec_ok(&mut s, "INSERT INTO ledger VALUES (1)");

    for (ddl, tail) in [
        ("CREATE TABLE entry (a nosuchtype)", "nosuchtype)"),
        ("ALTER TABLE ledger ADD b nosuchtype", "nosuchtype"),
        ("ALTER TABLE ledger MODIFY a nosuchtype", "nosuchtype"),
    ] {
        exec_ok(&mut s, "START TRANSACTION");
        exec_ok(&mut s, "INSERT INTO ledger VALUES (2)");
        send_query(&mut s, ddl);
        let (_, error) = read_packet(&mut s);
        let (code, state, message) = err_parts(&error);
        assert_eq!(query_scalar(&mut s, "SELECT COUNT(*) FROM ledger"), "2");
        exec_ok(&mut s, "ROLLBACK");
        assert_eq!(
            query_scalar(&mut s, "SELECT COUNT(*) FROM ledger"),
            "1",
            "{ddl}"
        );
        assert_eq!(query_scalar(&mut s, "SELECT a FROM ledger"), "1");
        assert_eq!((code, state.as_str()), (1064, "42000"), "{message}");
        assert!(
            message.ends_with(&format!("near '{tail}' at line 1")),
            "{message}"
        );
    }
}

#[test]
fn valid_ddl_with_an_execution_error_still_commits() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE ledger (a INT)");
    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "INSERT INTO ledger VALUES (1)");
    send_query(&mut s, "CREATE TABLE ledger (a INT)");
    let (_, error) = read_packet(&mut s);
    assert_eq!(err_parts(&error).0, 1050);
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(query_scalar(&mut s, "SELECT COUNT(*) FROM ledger"), "1");
}
