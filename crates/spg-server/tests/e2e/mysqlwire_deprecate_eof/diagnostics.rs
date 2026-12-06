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

#[test]
fn malformed_compound_intervals_set_execution_warning_count() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        let sql = "SELECT TIMESTAMP '2020-01-01 01:00:00' + INTERVAL '1:2:3' MINUTE_SECOND";

        send_query(&mut s, sql);
        assert_warning_rows(&mut s, modern, 1, 1);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 1);

        let id = prepare_no_params(&mut s, sql, modern);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
        for _ in 0..2 {
            execute_no_params(&mut s, id);
            assert_warning_rows(&mut s, modern, 1, 1);
            send_query(&mut s, "SHOW WARNINGS");
            assert_warning_rows(&mut s, modern, 0, 1);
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
