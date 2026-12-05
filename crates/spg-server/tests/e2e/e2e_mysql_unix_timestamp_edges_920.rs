use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

#[test]
fn unix_timestamp_distinguishes_invalid_and_out_of_range_dates() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "epoch");
    exec_ok(&mut s, "SET time_zone = '+00:00'");
    let rows = query_rows(
        &mut s,
        "SELECT UNIX_TIMESTAMP('x'), UNIX_TIMESTAMP('1960-01-01 00:00:00'), UNIX_TIMESTAMP(NULL)",
    );
    assert_eq!(
        rows,
        [vec![Some("0.000000".into()), Some("0".into()), None]]
    );
    assert_eq!(
        query_rows(&mut s, "SHOW WARNINGS"),
        [[
            Some("Warning".into()),
            Some("1292".into()),
            Some("Incorrect datetime value: 'x'".into()),
        ]]
    );
    let metadata: Vec<_> = defs(
        &mut s,
        "SELECT UNIX_TIMESTAMP('x'), UNIX_TIMESTAMP('1960-01-01 00:00:00')",
    )
    .into_iter()
    .map(|(_, charset, length, ty, flags, decimals)| (charset, length, ty, flags & 0x81, decimals))
    .collect();
    assert_eq!(metadata, [(63, 19, 0xf6, 0x81, 6), (63, 21, 0x08, 0x81, 0)]);
    let boundary = query_rows(
        &mut s,
        "SELECT UNIX_TIMESTAMP('1970-01-01 00:00:00.5'), UNIX_TIMESTAMP('1970-01-01 00:00:01.5'), \
         UNIX_TIMESTAMP('3001-01-18 23:59:59.999999'), UNIX_TIMESTAMP('3001-01-19 00:00:00')",
    );
    assert_eq!(
        boundary,
        [["0.0", "1.5", "32536771199.999999", "0"].map(|v| Some(v.into()))]
    );
    assert_eq!(
        query_rows(&mut s, "SHOW WARNINGS"),
        Vec::<Vec<Option<String>>>::new()
    );
}

#[test]
fn unix_timestamp_of_a_text_column_has_six_decimal_places() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "epoch");
    exec_ok(&mut s, "CREATE TABLE t (d VARCHAR(30))");
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES ('1960-01-01 00:00:00'), ('2024-01-02 00:00:00.5')",
    );
    assert_eq!(
        query_rows(&mut s, "SELECT UNIX_TIMESTAMP(d) FROM t ORDER BY d"),
        [
            [Some("0.000000".into())],
            [Some("1704153600.500000".into())]
        ]
    );
    let (code, state, message) = err_of(&mut s, "INSERT INTO t VALUES (UNIX_TIMESTAMP('x'))");
    assert_eq!(
        (code, state.as_str(), message.as_str()),
        (1292, "22007", "Incorrect datetime value: 'x'")
    );
}
