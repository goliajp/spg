use super::{
    CLIENT_DEPRECATE_EOF, CLIENT_PLUGIN_AUTH, CLIENT_PROTOCOL_41, CLIENT_SECURE_CONNECTION,
    assert_ok_info, assert_warning_rows, auth_with, execute_no_params, prepare_no_params,
    read_packet, send_query, spawn,
};
use std::net::TcpStream;

fn run_alter(s: &mut TcpStream, modern: bool, prepared: bool, sql: &str) {
    if prepared {
        let id = prepare_no_params(s, sql, modern);
        execute_no_params(s, id);
    } else {
        send_query(s, sql);
    }
}

fn assert_records(s: &mut TcpStream, records: u8) {
    assert_ok_info(
        s,
        records,
        2,
        0,
        &format!("Records: {records}  Duplicates: 0  Warnings: 0"),
    );
}

fn assert_rewritten_rows(s: &mut TcpStream, modern: bool) {
    send_query(s, "SELECT id, renamed, added FROM wire_alter ORDER BY id");
    assert_eq!(read_packet(s).1, [3]);
    for _ in 0..3 {
        assert_eq!(read_packet(s).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(s).1, [0xfe, 0, 0, 2, 0]);
    }
    assert_eq!(read_packet(s).1, [1, b'1', 1, b'8', 0xfb]);
    assert_eq!(read_packet(s).1, [1, b'2', 0xfb, 0xfb]);
    let terminator = read_packet(s).1;
    if modern {
        assert_eq!(terminator, [0xfe, 0, 0, 2, 0, 0, 0]);
    } else {
        assert_eq!(terminator, [0xfe, 0, 0, 2, 0]);
    }
}

#[test]
fn integer_rewrite_counts_visible_rows_in_text_and_prepared_alter() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for prepared in [false, true] {
            for sql in [
                "CREATE TABLE wire_alter (id INT PRIMARY KEY, b INT)",
                "INSERT INTO wire_alter VALUES (1,7),(2,NULL),(3,9)",
                "DELETE FROM wire_alter WHERE id=3",
                "UPDATE wire_alter SET b=8 WHERE id=1",
            ] {
                send_query(&mut s, sql);
                let packet = read_packet(&mut s).1;
                assert_eq!(packet[0], 0, "{sql}: {packet:?}");
            }
            for (sql, records) in [
                ("ALTER TABLE wire_alter ADD COLUMN added INT", 0),
                ("ALTER TABLE wire_alter MODIFY COLUMN b BIGINT", 2),
                ("ALTER TABLE wire_alter MODIFY COLUMN b BIGINT", 0),
                ("ALTER TABLE wire_alter CHANGE COLUMN b renamed INT", 2),
            ] {
                run_alter(&mut s, modern, prepared, sql);
                assert_records(&mut s, records);
            }
            assert_rewritten_rows(&mut s, modern);
            send_query(&mut s, "DROP TABLE wire_alter");
            assert_ok_info(&mut s, 0, 2, 0, "");
        }
    }
}

#[test]
fn integer_rewrite_reports_zero_records_for_an_empty_table() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for prepared in [false, true] {
            send_query(
                &mut s,
                "CREATE TABLE wire_alter (id INT PRIMARY KEY, b INT)",
            );
            assert_ok_info(&mut s, 0, 2, 0, "");
            run_alter(
                &mut s,
                modern,
                prepared,
                "ALTER TABLE wire_alter MODIFY COLUMN b BIGINT",
            );
            assert_records(&mut s, 0);
            send_query(&mut s, "DROP TABLE wire_alter");
            assert_ok_info(&mut s, 0, 2, 0, "");
        }
    }
}

#[test]
fn varchar_growth_reports_zero_records_in_text_and_prepared_alter() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = auth_alter(&addr, modern);
        for prepared in [false, true] {
            for populated in [false, true] {
                alter_fixture(&mut s, populated);
                for width in [25, 63] {
                    run_alter(
                        &mut s,
                        modern,
                        prepared,
                        &format!("ALTER TABLE wire_alter MODIFY COLUMN b VARCHAR({width})"),
                    );
                    assert_records(&mut s, 0);
                }
                assert_string_rows(&mut s, modern, "b", populated);
                send_query(
                    &mut s,
                    "UPDATE wire_alter SET b = REPEAT('a', 63) WHERE id = 1",
                );
                assert_eq!(read_packet(&mut s).1[1], u8::from(populated));
                send_query(&mut s, "DROP TABLE wire_alter");
                assert_ok_info(&mut s, 0, 2, 0, "");
            }
        }
    }
}

#[test]
fn utf8mb4_varchar_growth_counts_rewritten_rows() {
    assert_varchar_growth_records("utf8mb4", 63);
}

#[test]
fn latin1_varchar_growth_counts_rewritten_rows() {
    assert_varchar_growth_records("latin1", 255);
}

fn assert_varchar_growth_records(charset: &str, short_limit: u32) {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = auth_alter(&addr, modern);
        for prepared in [false, true] {
            for populated in [false, true] {
                send_query(
                    &mut s,
                    &format!(
                        "CREATE TABLE wire_alter (id INT PRIMARY KEY, b VARCHAR({}), \
                         UNIQUE KEY idx_b (b)) DEFAULT CHARSET={charset} COLLATE={charset}_bin",
                        short_limit - 1
                    ),
                );
                assert_ok_info(&mut s, 0, 2, 0, "");
                if populated {
                    send_query(
                        &mut s,
                        "INSERT INTO wire_alter VALUES (1,'old'),(2,NULL),(3,'gone')",
                    );
                    assert_records(&mut s, 3);
                    send_query(&mut s, "UPDATE wire_alter SET b='seven' WHERE id=1");
                    assert_eq!(read_packet(&mut s).1[..2], [0, 1]);
                    send_query(&mut s, "DELETE FROM wire_alter WHERE id=3");
                    assert_ok_info(&mut s, 1, 2, 0, "");
                }
                for (width, records) in [
                    (short_limit, 0),
                    (short_limit + 1, if populated { 2 } else { 0 }),
                    (short_limit + 2, 0),
                ] {
                    run_alter(
                        &mut s,
                        modern,
                        prepared,
                        &format!("ALTER TABLE wire_alter MODIFY COLUMN b VARCHAR({width})"),
                    );
                    assert_records(&mut s, records);
                }
                assert_string_rows(&mut s, modern, "b", populated);
                if populated {
                    send_query(&mut s, "INSERT INTO wire_alter VALUES (4,'Seven')");
                    assert_ok_info(&mut s, 1, 2, 0, "");
                    send_query(&mut s, "INSERT INTO wire_alter VALUES (5,'seven')");
                    assert_eq!(read_packet(&mut s).1[..3], [0xff, 0x26, 0x04]);
                }
                send_query(&mut s, "DROP TABLE wire_alter");
                assert_ok_info(&mut s, 0, 2, 0, "");
            }
        }
    }
}

#[test]
fn rename_reports_zero_records_in_text_and_prepared_alter() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = auth_alter(&addr, modern);
        for prepared in [false, true] {
            for populated in [false, true] {
                alter_fixture(&mut s, populated);
                run_alter(
                    &mut s,
                    modern,
                    prepared,
                    "ALTER TABLE wire_alter RENAME COLUMN b TO renamed",
                );
                assert_records(&mut s, 0);
                assert_string_rows(&mut s, modern, "renamed", populated);
                send_query(&mut s, "DROP TABLE wire_alter");
                assert_ok_info(&mut s, 0, 2, 0, "");
            }
        }
    }
}

fn auth_alter(addr: &str, modern: bool) -> TcpStream {
    let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
    auth_with(addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 })
}

fn alter_fixture(s: &mut TcpStream, populated: bool) {
    send_query(
        s,
        "CREATE TABLE wire_alter (id INT PRIMARY KEY, b VARCHAR(20))",
    );
    assert_ok_info(s, 0, 2, 0, "");
    if populated {
        send_query(s, "INSERT INTO wire_alter VALUES (1,'seven'),(2,NULL)");
        assert_records(s, 2);
    }
}

fn assert_string_rows(s: &mut TcpStream, modern: bool, column: &str, populated: bool) {
    send_query(
        s,
        &format!("SELECT id, {column} FROM wire_alter ORDER BY id"),
    );
    assert_eq!(read_packet(s).1, [2]);
    for _ in 0..2 {
        assert_eq!(read_packet(s).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(s).1, [0xfe, 0, 0, 2, 0]);
    }
    if populated {
        assert_eq!(read_packet(s).1, [1, b'1', 5, b's', b'e', b'v', b'e', b'n']);
        assert_eq!(read_packet(s).1, [1, b'2', 0xfb]);
    }
    let terminator = read_packet(s).1;
    if modern {
        assert_eq!(terminator, [0xfe, 0, 0, 2, 0, 0, 0]);
    } else {
        assert_eq!(terminator, [0xfe, 0, 0, 2, 0]);
    }
}

#[test]
fn alter_add_int_column_reports_its_ddl_info_and_warnings() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
    );
    send_query(&mut s, "CREATE TABLE wire_alter (a INT PRIMARY KEY)");
    assert_ok_info(&mut s, 0, 2, 0, "");
    for value in [1, 2] {
        send_query(&mut s, &format!("INSERT INTO wire_alter VALUES ({value})"));
        assert_ok_info(&mut s, 1, 2, 0, "");
    }
    send_query(
        &mut s,
        "ALTER TABLE wire_alter ADD COLUMN padded INT(5) ZEROFILL",
    );
    assert_ok_info(&mut s, 0, 2, 2, "Records: 0  Duplicates: 0  Warnings: 2");
    send_query(&mut s, "SHOW WARNINGS");
    assert_warning_rows(&mut s, false, 0, 2);
}
