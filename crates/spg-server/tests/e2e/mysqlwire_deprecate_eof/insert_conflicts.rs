use std::net::TcpStream;

use super::{
    CLIENT_DEPRECATE_EOF, CLIENT_PLUGIN_AUTH, CLIENT_PROTOCOL_41, CLIENT_SECURE_CONNECTION,
    assert_ok_info, auth_with, execute_no_params, prepare_no_params, read_packet, send_query,
    spawn,
};

fn query_ok(stream: &mut TcpStream, sql: &str, affected: u8, status: u8) {
    send_query(stream, sql);
    assert_ok_info(stream, affected, status, 0, "");
}

fn execute(stream: &mut TcpStream, sql: &str, modern: bool, prepared: bool) {
    if prepared {
        let id = prepare_no_params(stream, sql, modern);
        execute_no_params(stream, id);
    } else {
        send_query(stream, sql);
    }
}

fn assert_rows(
    stream: &mut TcpStream,
    sql: &str,
    modern: bool,
    status: u8,
    cols: u8,
    rows: &[&[&str]],
) {
    send_query(stream, sql);
    assert_eq!(read_packet(stream).1, [cols]);
    for _ in 0..cols {
        assert_eq!(read_packet(stream).1[0], 3);
    }
    let eof = [0xfe, 0, 0, status, 0];
    if !modern {
        assert_eq!(read_packet(stream).1, eof);
    }
    for row in rows {
        let mut expected = Vec::new();
        for value in *row {
            expected.push(u8::try_from(value.len()).unwrap());
            expected.extend_from_slice(value.as_bytes());
        }
        assert_eq!(read_packet(stream).1, expected, "{sql}");
    }
    let mut end = eof.to_vec();
    if modern {
        end.extend([0, 0]);
    }
    assert_eq!(read_packet(stream).1, end, "{sql}");
}

#[test]
fn insert_ignore_reports_only_the_keys_that_skipped_rows() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for prepared in [false, true] {
            query_ok(
                &mut s,
                "CREATE TABLE wire_ig (id INT PRIMARY KEY, code VARCHAR(12), UNIQUE KEY uq_code (code))",
                0,
                2,
            );
            if prepared {
                query_ok(&mut s, "START TRANSACTION", 0, 3);
            }
            let status = if prepared { 3 } else { 2 };
            query_ok(&mut s, "INSERT INTO wire_ig VALUES (1,'alpha')", 1, status);
            execute(
                &mut s,
                "INSERT IGNORE INTO wire_ig VALUES (1,'ignored'),(2,'ALPHA'),(3,'gamma'),(3,'extra')",
                modern,
                prepared,
            );
            assert_ok_info(
                &mut s,
                1,
                status,
                3,
                "Records: 4  Duplicates: 3  Warnings: 3",
            );
            assert_rows(
                &mut s,
                "SHOW COUNT(*) WARNINGS",
                modern,
                status,
                1,
                &[&["3"]],
            );
            assert_rows(
                &mut s,
                "SHOW WARNINGS",
                modern,
                status,
                3,
                &[
                    &[
                        "Warning",
                        "1062",
                        "Duplicate entry '1' for key 'wire_ig.PRIMARY'",
                    ],
                    &[
                        "Warning",
                        "1062",
                        "Duplicate entry 'ALPHA' for key 'wire_ig.uq_code'",
                    ],
                    &[
                        "Warning",
                        "1062",
                        "Duplicate entry '3' for key 'wire_ig.PRIMARY'",
                    ],
                ],
            );
            assert_rows(
                &mut s,
                "SELECT * FROM wire_ig ORDER BY id",
                modern,
                status,
                2,
                &[&["1", "alpha"], &["3", "gamma"]],
            );
            assert_rows(&mut s, "SHOW WARNINGS", modern, status, 3, &[]);

            execute(
                &mut s,
                "INSERT IGNORE INTO wire_ig VALUES (1,'ignored')",
                modern,
                prepared,
            );
            assert_ok_info(&mut s, 0, status, 1, "");
            execute(
                &mut s,
                "INSERT IGNORE INTO wire_ig VALUES (4,'abcdefghijklmn'),(5,'echo')",
                modern,
                prepared,
            );
            assert_ok_info(
                &mut s,
                2,
                status,
                1,
                "Records: 2  Duplicates: 0  Warnings: 1",
            );
            assert_rows(
                &mut s,
                "SHOW COUNT(*) WARNINGS",
                modern,
                status,
                1,
                &[&["1"]],
            );
            if prepared {
                query_ok(&mut s, "ROLLBACK", 0, 2);
                assert_rows(
                    &mut s,
                    "SELECT * FROM wire_ig ORDER BY id",
                    modern,
                    2,
                    2,
                    &[],
                );
            }
            query_ok(&mut s, "DROP TABLE wire_ig", 0, 2);
        }
    }
}

#[test]
fn duplicate_update_counts_changed_rows_and_leaves_noop_rows_out() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for prepared in [false, true] {
            query_ok(
                &mut s,
                "CREATE TABLE wire_up (id INT PRIMARY KEY, code VARCHAR(12), v INT, UNIQUE KEY uq_code (code))",
                0,
                2,
            );
            if prepared {
                query_ok(&mut s, "START TRANSACTION", 0, 3);
            }
            let status = if prepared { 3 } else { 2 };
            send_query(
                &mut s,
                "INSERT INTO wire_up VALUES (1,'alpha',10),(2,'beta',20),(3,'gamma',30)",
            );
            assert_ok_info(
                &mut s,
                3,
                status,
                0,
                "Records: 3  Duplicates: 0  Warnings: 0",
            );
            execute(
                &mut s,
                "INSERT INTO wire_up VALUES (1,'ignored',99),(8,'BETA',21),(3,'ignored',31),(4,'delta',40)                 ON DUPLICATE KEY UPDATE v=CASE id WHEN 1 THEN 11 WHEN 2 THEN 21 ELSE v END",
                modern,
                prepared,
            );
            assert_ok_info(
                &mut s,
                5,
                status,
                0,
                "Records: 4  Duplicates: 2  Warnings: 0",
            );
            assert_rows(
                &mut s,
                "SELECT * FROM wire_up ORDER BY id",
                modern,
                status,
                3,
                &[
                    &["1", "alpha", "11"],
                    &["2", "beta", "21"],
                    &["3", "gamma", "30"],
                    &["4", "delta", "40"],
                ],
            );
            execute(
                &mut s,
                "INSERT INTO wire_up VALUES (1,'ignored',99) ON DUPLICATE KEY UPDATE v=v",
                modern,
                prepared,
            );
            assert_ok_info(&mut s, 0, status, 0, "");
            if prepared {
                query_ok(&mut s, "COMMIT", 0, 2);
                assert_rows(
                    &mut s,
                    "SELECT v FROM wire_up WHERE id=2",
                    modern,
                    2,
                    1,
                    &[&["21"]],
                );
            }
            query_ok(&mut s, "DROP TABLE wire_up", 0, 2);
        }
    }
}

#[test]
fn insert_ignore_keeps_rows_with_equal_nonunique_index_keys() {
    let (_guard, addr) = spawn();
    let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
    let mut s = auth_with(&addr, caps);
    query_ok(
        &mut s,
        "CREATE TABLE wire_nonunique (v INT, KEY key_v(v))",
        0,
        2,
    );
    query_ok(&mut s, "INSERT INTO wire_nonunique VALUES (1)", 1, 2);
    send_query(&mut s, "INSERT IGNORE INTO wire_nonunique VALUES (1),(1)");
    assert_ok_info(&mut s, 2, 2, 0, "Records: 2  Duplicates: 0  Warnings: 0");
    assert_rows(
        &mut s,
        "SELECT COUNT(*) FROM wire_nonunique",
        false,
        2,
        1,
        &[&["3"]],
    );
}
