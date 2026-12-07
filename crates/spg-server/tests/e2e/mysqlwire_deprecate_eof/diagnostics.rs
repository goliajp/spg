use super::{
    CLIENT_DEPRECATE_EOF, CLIENT_PLUGIN_AUTH, CLIENT_PROTOCOL_41, CLIENT_SECURE_CONNECTION,
    assert_ok_info, assert_warning_rows, auth_with, execute_no_params, prepare_no_params,
    prepare_with_warnings, read_packet, send_query, spawn,
};

#[test]
fn warning_counts_belong_to_the_execution_that_produced_them() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });

        let table = if modern {
            "warning_wire_modern"
        } else {
            "warning_wire_legacy"
        };
        send_query(&mut s, &format!("CREATE TABLE {table} (a INT(5) ZEROFILL)"));
        assert_ok_info(&mut s, 0, 2, 2, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);

        send_query(&mut s, "DROP TABLE IF EXISTS warning_wire_missing");
        assert_eq!(read_packet(&mut s).1, [0, 0, 0, 2, 0, 1, 0]);
        for sql in [
            "SHOW WARNINGS",
            "SHOW COUNT(*) WARNINGS",
            "SELECT @@warning_count",
        ] {
            send_query(&mut s, sql);
            assert_warning_rows(&mut s, modern, 0, 1);
        }
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        send_query(&mut s, "SELECT 1/0");
        assert_warning_rows(&mut s, modern, 1, 1);
        let select = prepare_no_params(&mut s, "SELECT 1/0", modern);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
        execute_no_params(&mut s, select);
        assert_warning_rows(&mut s, modern, 1, 1);

        let drop = prepare_no_params(&mut s, "DROP TABLE IF EXISTS warning_wire_missing", modern);
        execute_no_params(&mut s, drop);
        assert_eq!(read_packet(&mut s).1, [0, 0, 0, 2, 0, 1, 0]);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 1);
        send_query(&mut s, "SELECT 1");
        assert_warning_rows(&mut s, modern, 0, 1);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
    }
}

fn interval_result(s: &mut std::net::TcpStream, modern: bool, value: &[u8], warnings: u16) {
    assert_eq!(read_packet(s).1, [1]);
    assert_eq!(read_packet(s).1[0], 3);
    if !modern {
        assert_eq!(read_packet(s).1, [0xfe, 0, 0, 2, 0]);
    }
    assert_eq!(read_packet(s).1, value);
    let end = read_packet(s).1;
    let warning_offset = if modern { 5 } else { 1 };
    assert_eq!(end[0], 0xfe);
    assert_eq!(
        &end[warning_offset..warning_offset + 2],
        &warnings.to_le_bytes()
    );
}

fn interval_warning(s: &mut std::net::TcpStream, modern: bool, base: &str, quantity: &str) {
    use crate::e2e_mysqlwire_stmt::read_lenenc_string;

    send_query(s, "SHOW WARNINGS");
    assert_eq!(read_packet(s).1, [3]);
    for _ in 0..3 {
        assert_eq!(read_packet(s).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(s).1, [0xfe, 0, 0, 2, 0]);
    }
    let warning = read_packet(s).1;
    let (level, level_len) = read_lenenc_string(&warning, 0);
    let (code, code_len) = read_lenenc_string(&warning, level_len);
    let (message, _) = read_lenenc_string(&warning, level_len + code_len);
    assert_eq!(level, b"Warning");
    assert_eq!(code, b"6527");
    let expected =
        format!("DATETIME value is out of range in '({base} + interval {quantity} minute_second)'");
    assert_eq!(String::from_utf8(message).unwrap(), expected);
    assert_eq!(read_packet(s).1[0], 0xfe);
}

#[test]
fn malformed_compound_interval_warnings_distinguish_casts_and_literals() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for (input, label) in [
            ("(cAsT('2020-01-01' AS DATE))", "cast('2020-01-01' as date)"),
            (
                "CAST('2020-01-01 01:00:00' AS DATETIME)",
                "cast('2020-01-01 01:00:00' as datetime)",
            ),
            ("DATE '2020-01-01'", "DATE'2020-01-01'"),
            (
                "TIMESTAMP '2020-01-01 01:00:00'",
                "TIMESTAMP'2020-01-01 01:00:00'",
            ),
        ] {
            let sql = format!("SELECT {input} + INTERVAL '1:2:3' MINUTE_SECOND");
            send_query(&mut s, &sql);
            interval_result(&mut s, modern, &[0xfb], 1);
            interval_warning(&mut s, modern, label, "'1:2:3'");

            let id = prepare_no_params(&mut s, &sql, modern);
            send_query(&mut s, "SHOW WARNINGS");
            assert_warning_rows(&mut s, modern, 0, 0);
            execute_no_params(&mut s, id);
            interval_result(&mut s, modern, &[0, 4], 1);
            interval_warning(&mut s, modern, label, "'1:2:3'");
        }
    }
}

#[test]
fn malformed_compound_interval_warnings_keep_the_quantity_parameter() {
    use super::write_packet;
    use crate::e2e_mysqlwire_stmt::send_prepare;

    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        send_prepare(
            &mut s,
            "SELECT TIMESTAMP '2020-01-01 01:00:00' + INTERVAL ? MINUTE_SECOND",
        );
        let ok = read_packet(&mut s).1;
        assert_eq!(&ok[5..12], &[1, 0, 1, 0, 0, 0, 0]);
        for _ in 0..2 {
            assert_eq!(read_packet(&mut s).1[0], 3);
            if !modern {
                assert_eq!(read_packet(&mut s).1[0], 0xfe);
            }
        }
        let valid = [0, 0, 7, 0xe4, 7, 1, 1, 1, 1, 30];
        for (quantity, value, count) in [
            (b"1:2:3".as_slice(), &[0, 4][..], 1),
            (b"1:30".as_slice(), valid.as_slice(), 0),
            (b"1:2:3".as_slice(), &[0, 4][..], 1),
        ] {
            let mut execute = vec![0x17];
            execute.extend_from_slice(&ok[1..5]);
            execute.extend_from_slice(&[0, 1, 0, 0, 0, 0, 1, 0xfd, 0, quantity.len() as u8]);
            execute.extend_from_slice(quantity);
            write_packet(&mut s, 0, &execute);
            interval_result(&mut s, modern, value, count);
            if count > 0 {
                interval_warning(&mut s, modern, "TIMESTAMP'2020-01-01 01:00:00'", "?");
            } else {
                send_query(&mut s, "SHOW WARNINGS");
                assert_warning_rows(&mut s, modern, 0, 0);
            }
        }
    }
}

#[test]
fn numeric_declaration_warnings_belong_to_binary_prepare() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        let table = if modern { "decl_modern" } else { "decl_legacy" };
        let create = format!("CREATE TABLE {table} (a INT(5) ZEROFILL)");
        let alter = format!("ALTER TABLE {table} ADD COLUMN b INT(5) ZEROFILL");
        let drop = format!("DROP TABLE {table}");
        let id = prepare_with_warnings(&mut s, &create, modern, 2);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);
        execute_no_params(&mut s, id);
        assert_ok_info(&mut s, 0, 2, 0, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        let alter_id = prepare_with_warnings(&mut s, &alter, modern, 2);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);
        execute_no_params(&mut s, alter_id);
        assert_ok_info(&mut s, 0, 2, 0, "Records: 0  Duplicates: 0  Warnings: 0");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        send_query(&mut s, &drop);
        assert_ok_info(&mut s, 0, 2, 0, "");
        execute_no_params(&mut s, id);
        assert_ok_info(&mut s, 0, 2, 0, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
    }
}

#[test]
fn row_ordering_warns_once_per_evaluated_operand() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        send_query(&mut s, "DROP TABLE IF EXISTS row_warnings");
        assert_eq!(read_packet(&mut s).1[0], 0);
        send_query(
            &mut s,
            "CREATE TABLE row_warnings (a VARCHAR(8), b VARCHAR(8))",
        );
        assert_eq!(read_packet(&mut s).1[0], 0);
        send_query(
            &mut s,
            "INSERT INTO row_warnings VALUES ('1abc','1abc'),('2','2abc'),('1abc','1abc')",
        );
        assert_eq!(read_packet(&mut s).1[0], 0);

        // each equal first pair reaches the second pair; the unequal pair skips it
        let sql = "SELECT (a,b)>=(1,(SELECT 1)) FROM row_warnings";
        send_query(&mut s, sql);
        assert_warning_rows(&mut s, modern, 4, 3);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 4);

        let id = prepare_no_params(&mut s, sql, modern);
        for _ in 0..2 {
            execute_no_params(&mut s, id);
            assert_warning_rows(&mut s, modern, 4, 3);
            send_query(&mut s, "SHOW WARNINGS");
            assert_warning_rows(&mut s, modern, 0, 4);
        }
    }
}

#[test]
fn missing_mysql_database_if_exists_publishes_note() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        let sql = "DROP DATABASE IF EXISTS wire_missing_db";
        let id = prepare_no_params(&mut s, sql, modern);
        for prepared in [false, true] {
            if prepared {
                execute_no_params(&mut s, id);
            } else {
                send_query(&mut s, sql);
            }
            assert_eq!(&read_packet(&mut s).1[5..], &[1, 0]);
            send_query(&mut s, "SHOW WARNINGS");
            assert_eq!(read_packet(&mut s).1, [3]);
            for _ in 0..3 {
                assert_eq!(read_packet(&mut s).1[0], 3);
            }
            if !modern {
                assert_eq!(read_packet(&mut s).1, [0xfe, 0, 0, 2, 0]);
            }
            let message = b"Can't drop database 'wire_missing_db'; database doesn't exist";
            let mut row = b"\x04Note\x041008".to_vec();
            row.push(u8::try_from(message.len()).unwrap());
            row.extend_from_slice(message);
            assert_eq!(read_packet(&mut s).1, row);
            let end = if modern {
                &[0xfe, 0, 0, 2, 0, 0, 0][..]
            } else {
                &[0xfe, 0, 0, 2, 0][..]
            };
            assert_eq!(read_packet(&mut s).1, end);
        }
    }
}
