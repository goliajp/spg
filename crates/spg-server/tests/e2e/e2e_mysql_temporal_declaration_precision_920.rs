use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, err_parts, exec_ok, query_rows, query_scalar, read_packet, spawn,
    write_packet,
};

fn precision_error(precision: u16, column: &str) -> (u16, String, String) {
    (
        1426,
        String::from("42000"),
        format!("Too-big precision {precision} specified for '{column}'. Maximum is 6."),
    )
}

#[test]
fn rejected_temporal_declarations_leave_no_table_or_columns() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    for (ty, precision) in [("timestamp", 7), ("datetime", 256), ("time", 7)] {
        let ddl =
            format!("CREATE TABLE too_precise (id INT, `Written Col` {ty}({precision}), tail INT)");
        let expected = precision_error(precision, "Written Col");
        assert_eq!(err_of(&mut stream, &ddl), expected);
        assert_eq!(
            query_rows(&mut stream, "SHOW WARNINGS"),
            [vec![
                Some("Error".into()),
                Some("1426".into()),
                Some(expected.2)
            ]]
        );
        assert_eq!(err_of(&mut stream, "SHOW CREATE TABLE too_precise").0, 1146);
        assert_eq!(
            query_scalar(
                &mut stream,
                "SELECT count(*) FROM information_schema.columns WHERE table_name = 'too_precise'"
            ),
            "0"
        );
    }
    exec_ok(
        &mut stream,
        "CREATE TABLE too_precise (t timestamp, d datetime(0), m time(3), t6 timestamp(6))",
    );
    let definition = query_rows(&mut stream, "SHOW CREATE TABLE too_precise");
    let ddl = definition[0][1].as_deref().unwrap();
    for spelling in [
        "`t` timestamp ",
        "`d` datetime ",
        "`m` time(3) ",
        "`t6` timestamp(6) ",
    ] {
        assert!(ddl.contains(spelling), "{ddl}");
    }
    assert_eq!(
        err_of(
            &mut stream,
            "CREATE TABLE IF NOT EXISTS too_precise (`First Bad` datetime(7), d timestamp(7))"
        ),
        precision_error(7, "First Bad")
    );
}

#[test]
fn binary_prepare_rejects_excessive_temporal_precision_before_execute() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    for ty in ["timestamp", "datetime", "time"] {
        let sql = format!("CREATE TABLE binary_rejected (id INT, c {ty}(7))");
        let mut payload = vec![0x16];
        payload.extend_from_slice(sql.as_bytes());
        write_packet(&mut stream, 0, &payload);
        let (_, response) = read_packet(&mut stream);
        assert_eq!(response[0], 0xff, "{sql}: {response:?}");
        assert_eq!(err_parts(&response), precision_error(7, "c"));
        assert_eq!(
            err_of(&mut stream, "SHOW CREATE TABLE binary_rejected").0,
            1146
        );
    }
    write_packet(
        &mut stream,
        0,
        b"\x16CREATE TABLE binary_rejected (id INT, c datetime(6))",
    );
    let (_, response) = read_packet(&mut stream);
    assert_eq!(response[0], 0, "{response:?}");
    let mut execute = vec![0x17];
    execute.extend_from_slice(&response[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(&mut stream, 0, &execute);
    let (_, response) = read_packet(&mut stream);
    assert_eq!(response[0], 0, "{response:?}");
}

#[test]
fn alter_temporal_precision_is_checked_before_any_table_change() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    exec_ok(
        &mut stream,
        "CREATE TABLE alter_precision (id INT PRIMARY KEY, d DATETIME(3), m TIME(3))",
    );
    exec_ok(
        &mut stream,
        "INSERT INTO alter_precision VALUES (7, '2020-01-02 03:04:05.123', '03:04:05.456')",
    );
    let rows = query_rows(&mut stream, "SELECT * FROM alter_precision");
    let definition = query_rows(&mut stream, "SHOW CREATE TABLE alter_precision");
    for (sql, precision, name) in [
        (
            "ALTER TABLE alter_precision ADD COLUMN `Written Add` TIMESTAMP(7)",
            7,
            "Written Add",
        ),
        (
            "ALTER TABLE alter_precision MODIFY d DATETIME(256)",
            256,
            "d",
        ),
        (
            "ALTER TABLE alter_precision CHANGE m `Written Change` TIME(7)",
            7,
            "Written Change",
        ),
        (
            "ALTER TABLE alter_precision ADD c INT, ADD `First Bad` DATETIME(7), ADD later TIME(9)",
            7,
            "First Bad",
        ),
        ("ALTER TABLE no_table ADD c DATETIME(7)", 7, "c"),
    ] {
        assert_alter_precision_error(&mut stream, sql, precision, name);
    }
    assert_eq!(
        query_rows(&mut stream, "SELECT * FROM alter_precision"),
        rows
    );
    assert_eq!(
        query_rows(&mut stream, "SHOW CREATE TABLE alter_precision"),
        definition
    );
}

fn assert_alter_precision_error(
    stream: &mut std::net::TcpStream,
    sql: &str,
    precision: u16,
    name: &str,
) {
    let expected = precision_error(precision, name);
    assert_eq!(err_of(stream, sql), expected, "{sql}");
    let diagnostics = [vec![
        Some("Error".into()),
        Some("1426".into()),
        Some(expected.2.clone()),
    ]];
    assert_eq!(query_rows(stream, "SHOW WARNINGS"), diagnostics);
    let mut payload = vec![0x16];
    payload.extend_from_slice(sql.as_bytes());
    write_packet(stream, 0, &payload);
    let (_, response) = read_packet(stream);
    assert_eq!(response[0], 0xff, "{sql}: {response:?}");
    assert_eq!(err_parts(&response), expected, "{sql}");
    assert_eq!(query_rows(stream, "SHOW WARNINGS"), diagnostics);
}

#[test]
fn binary_alter_accepts_the_maximum_temporal_precision() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    exec_ok(&mut stream, "CREATE TABLE alter_precision (id INT)");
    write_packet(
        &mut stream,
        0,
        b"\x16ALTER TABLE alter_precision ADD legal TIME(6)",
    );
    let (_, response) = read_packet(&mut stream);
    assert_eq!(response[0], 0, "{response:?}");
    let mut execute = vec![0x17];
    execute.extend_from_slice(&response[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(&mut stream, 0, &execute);
    let (_, response) = read_packet(&mut stream);
    assert_eq!(response[0], 0, "{response:?}");
    assert_eq!(
        query_scalar(
            &mut stream,
            "SELECT datetime_precision FROM information_schema.columns WHERE table_name = 'alter_precision' AND column_name = 'legal'"
        ),
        "6"
    );
}

#[test]
fn columns_catalog_reports_mysql_temporal_precision() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    exec_ok(
        &mut stream,
        "CREATE TABLE temporal_precision (         ts TIMESTAMP, ts0 TIMESTAMP(0), ts3 TIMESTAMP(3), ts6 TIMESTAMP(6),          dt DATETIME, dt0 DATETIME(0), dt3 DATETIME(3), dt6 DATETIME(6),          tm TIME, tm0 TIME(0), tm3 TIME(3), tm6 TIME(6),          d DATE, y YEAR, n INT, s VARCHAR(8))",
    );
    let expected = [
        ("ts", "timestamp", Some("0")),
        ("ts0", "timestamp", Some("0")),
        ("ts3", "timestamp(3)", Some("3")),
        ("ts6", "timestamp(6)", Some("6")),
        ("dt", "datetime", Some("0")),
        ("dt0", "datetime", Some("0")),
        ("dt3", "datetime(3)", Some("3")),
        ("dt6", "datetime(6)", Some("6")),
        ("tm", "time", Some("0")),
        ("tm0", "time", Some("0")),
        ("tm3", "time(3)", Some("3")),
        ("tm6", "time(6)", Some("6")),
        ("d", "date", None),
        ("y", "year", None),
        ("n", "int", None),
        ("s", "varchar(8)", None),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(name, ty, precision)| {
            vec![
                Some(name.into()),
                Some(ty.into()),
                precision.map(String::from),
            ]
        })
        .collect();
    assert_eq!(
        query_rows(
            &mut stream,
            "SELECT column_name, column_type, datetime_precision FROM information_schema.columns              WHERE table_name = 'temporal_precision' ORDER BY ordinal_position"
        ),
        expected
    );
}
