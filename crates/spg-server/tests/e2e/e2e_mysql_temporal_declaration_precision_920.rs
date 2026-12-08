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
