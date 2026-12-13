use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, exec_ok, query_rows, query_scalar, read_packet, read_rows, send_query,
    spawn,
};

#[test]
fn from_dual_uses_one_row_without_a_table() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    send_query(&mut s, "SELECT 1 FROM DUAL");
    let (_, header) = read_packet(&mut s);
    assert_eq!(header, [1], "{}", String::from_utf8_lossy(&header));
    assert_eq!(read_rows(&mut s, &header), [vec![Some(String::from("1"))]]);
    assert_eq!(
        query_rows(&mut s, "SELECT 1 FROM dual WHERE 0"),
        Vec::<Vec<Option<String>>>::new(),
    );
    assert_eq!(query_scalar(&mut s, "SELECT COUNT(*) FROM dual"), "1");
    assert_eq!(err_of(&mut s, "SELECT * FROM DUAL").0, 1096);
    assert_eq!(err_of(&mut s, "SELECT 1 FROM DUAL AS d").0, 1064);
    exec_ok(&mut s, "CREATE DATABASE dual_fixture");
    exec_ok(&mut s, "USE dual_fixture");
    exec_ok(&mut s, "CREATE TABLE `dual` (x INT)");
    exec_ok(&mut s, "INSERT INTO `dual` VALUES (9), (11)");
    assert_eq!(query_scalar(&mut s, "SELECT COUNT(*) FROM dual"), "1");
    assert_eq!(query_scalar(&mut s, "SELECT SUM(x) FROM `dual`"), "20");
    assert_eq!(
        query_scalar(&mut s, "SELECT SUM(x) FROM dual_fixture.dual"),
        "20"
    );
}
