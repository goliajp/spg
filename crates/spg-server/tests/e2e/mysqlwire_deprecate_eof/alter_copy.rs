use super::{
    CLIENT_DEPRECATE_EOF, CLIENT_PLUGIN_AUTH, CLIENT_PROTOCOL_41, CLIENT_SECURE_CONNECTION,
    assert_ok_info, auth_with, execute_no_params, prepare_no_params, read_packet, send_query,
    spawn,
};
use std::net::TcpStream;

fn with_protocols(mut test: impl FnMut(&mut TcpStream, bool, bool)) {
    let (_guard, addr) = spawn();
    let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
    for modern in [false, true] {
        let mut conn = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        for prepared in [false, true] {
            test(&mut conn, modern, prepared);
        }
    }
}

fn query_ok(conn: &mut TcpStream, sql: &str) {
    send_query(conn, sql);
    let packet = read_packet(conn).1;
    assert_eq!(packet[0], 0, "{sql}: {packet:?}");
}

fn fixture(conn: &mut TcpStream, populated: bool) {
    query_ok(
        conn,
        "CREATE TABLE copy_t (a INT PRIMARY KEY, b VARCHAR(62) DEFAULT 'Base', \
         c INT DEFAULT 13, UNIQUE KEY idx_b (b)) DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
    );
    if populated {
        query_ok(
            conn,
            "INSERT INTO copy_t VALUES (1,'Seven',300),(2,NULL,0),(3,'gone',9)",
        );
        query_ok(conn, "DELETE FROM copy_t WHERE a=3");
        query_ok(conn, "UPDATE copy_t SET c=301 WHERE a=1");
    }
}

fn alter(conn: &mut TcpStream, modern: bool, prepared: bool, clause: &str) {
    let sql = format!("ALTER TABLE copy_t {clause}");
    if prepared {
        let id = prepare_no_params(conn, &sql, modern);
        execute_no_params(conn, id);
    } else {
        send_query(conn, &sql);
    }
}

fn assert_records(conn: &mut TcpStream, records: u8) {
    assert_ok_info(
        conn,
        records,
        2,
        0,
        &format!("Records: {records}  Duplicates: 0  Warnings: 0"),
    );
}

fn rows(conn: &mut TcpStream, modern: bool, sql: &str, cols: u8, expected: &[&[u8]]) {
    send_query(conn, sql);
    assert_eq!(read_packet(conn).1, [cols], "{sql}");
    for _ in 0..cols {
        assert_eq!(read_packet(conn).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(conn).1, [0xfe, 0, 0, 2, 0]);
    }
    for row in expected {
        assert_eq!(&read_packet(conn).1, row, "{sql}");
    }
    assert_eq!(read_packet(conn).1[0], 0xfe, "{sql}");
}

fn assert_error(conn: &mut TcpStream, code: u16) {
    let packet = read_packet(conn).1;
    assert_eq!(
        packet[..3],
        [0xff, code as u8, (code >> 8) as u8],
        "{packet:?}"
    );
}

fn retained_rows(conn: &mut TcpStream, modern: bool) {
    rows(
        conn,
        modern,
        "SELECT * FROM copy_t ORDER BY a",
        3,
        &[b"\x011\x05Seven\x03301", b"\x012\xfb\x010"],
    );
    rows(
        conn,
        modern,
        "SELECT a FROM copy_t WHERE b='Seven'",
        1,
        &[b"\x011"],
    );
    send_query(conn, "INSERT INTO copy_t VALUES (11,'Seven',11)");
    assert_error(conn, 1062);
}

#[test]
fn copy_modify_integer_counts_visible_rows_and_changes_the_default() {
    with_protocols(|conn, modern, prepared| {
        for clause in [
            "MODIFY COLUMN c BIGINT DEFAULT 41, ALGORITHM=COPY",
            "ALGORITHM COPY, MODIFY c BIGINT DEFAULT 41",
            "MODIFY c BIGINT DEFAULT 41, ALGORITHM COPY",
            "ALGORITHM=COPY, MODIFY COLUMN c BIGINT DEFAULT 41",
            "MODIFY c BIGINT DEFAULT 41",
        ] {
            fixture(conn, true);
            alter(conn, modern, prepared, clause);
            assert_records(conn, 2);
            retained_rows(conn, modern);
            query_ok(conn, "INSERT INTO copy_t (a) VALUES (10)");
            rows(
                conn,
                modern,
                "SELECT c FROM copy_t WHERE a=10",
                1,
                &[b"\x0241"],
            );
            query_ok(conn, "DROP TABLE copy_t");
        }
    });
}

#[test]
fn modify_varchar_reports_records_for_copy_and_implicit_widening() {
    with_protocols(|conn, modern, prepared| {
        for (clause, records, default) in [
            (
                "MODIFY b VARCHAR(63) DEFAULT 'Base', ALGORITHM=COPY",
                2,
                b"\x04Base" as &[u8],
            ),
            ("MODIFY b VARCHAR(63) DEFAULT 'Base'", 0, b"\x04Base"),
            (
                "MODIFY b VARCHAR(64) DEFAULT 'Base', ALGORITHM=COPY",
                2,
                b"\x04Base" as &[u8],
            ),
            ("MODIFY b VARCHAR(64) DEFAULT 'Base'", 2, b"\x04Base"),
            (
                "MODIFY b VARCHAR(63) DEFAULT 'More', ALGORITHM=COPY",
                2,
                b"\x04More",
            ),
            ("MODIFY b VARCHAR(63) DEFAULT 'More'", 0, b"\x04More"),
            (
                "MODIFY b VARCHAR(64) DEFAULT 'More', ALGORITHM=COPY",
                2,
                b"\x04More",
            ),
        ] {
            fixture(conn, true);
            alter(conn, modern, prepared, clause);
            assert_records(conn, records);
            retained_rows(conn, modern);
            query_ok(conn, "INSERT INTO copy_t (a) VALUES (10)");
            rows(
                conn,
                modern,
                "SELECT b FROM copy_t WHERE a=10",
                1,
                &[default],
            );
            query_ok(conn, "DROP TABLE copy_t");
        }
    });
}

#[test]
fn varchar_widening_preserves_the_ok_packet_for_a_folded_default() {
    with_protocols(|conn, modern, prepared| {
        fixture(conn, true);
        alter(conn, modern, prepared, "MODIFY b VARCHAR(63) DEFAULT 1 + 2");
        assert_ok_info(conn, 0, 2, 0, "");
        query_ok(conn, "INSERT INTO copy_t (a) VALUES (10)");
        rows(
            conn,
            modern,
            "SELECT b FROM copy_t WHERE a=10",
            1,
            &[b"\x013"],
        );
        query_ok(conn, "DROP TABLE copy_t");
    });
}

#[test]
fn copy_modify_reports_zero_records_on_an_empty_table() {
    with_protocols(|conn, modern, prepared| {
        fixture(conn, false);
        alter(conn, modern, prepared, "MODIFY c BIGINT, ALGORITHM=COPY");
        assert_records(conn, 0);
        rows(conn, modern, "SELECT * FROM copy_t", 3, &[]);
        query_ok(conn, "DROP TABLE copy_t");
    });
}

#[test]
fn copy_modify_leaves_the_old_column_on_conversion_error() {
    with_protocols(|conn, modern, prepared| {
        fixture(conn, true);
        alter(
            conn,
            modern,
            prepared,
            "MODIFY c TINYINT NOT NULL DEFAULT 41, ALGORITHM=COPY",
        );
        assert_error(conn, 1264);
        retained_rows(conn, modern);
        query_ok(conn, "INSERT INTO copy_t (a,c) VALUES (10,301)");
        query_ok(conn, "INSERT INTO copy_t (a,b) VALUES (20,'Other')");
        rows(
            conn,
            modern,
            "SELECT c FROM copy_t WHERE a=20",
            1,
            &[b"\x0213"],
        );
        query_ok(conn, "DROP TABLE copy_t");
    });
}

#[test]
fn copy_modify_rejects_other_algorithms_and_mixed_subactions() {
    with_protocols(|conn, modern, prepared| {
        fixture(conn, true);
        let command = if prepared { 0x16 } else { 0x03 };
        for clause in [
            "MODIFY c BIGINT, ALGORITHM=INPLACE",
            "MODIFY c BIGINT, ALGORITHM=INSTANT",
            "MODIFY c BIGINT, ALGORITHM=DEFAULT",
            "MODIFY c BIGINT, ALGORITHM=NOPE",
            "MODIFY c BIGINT, ALGORITHM=COPY, ALGORITHM=COPY",
            "MODIFY c BIGINT, ALGORITHM=COPY, ADD d INT",
            "CHANGE c d BIGINT, ALGORITHM=COPY",
        ] {
            let sql = format!("ALTER TABLE copy_t {clause}");
            super::write_packet(conn, 0, &[&[command], sql.as_bytes()].concat());
            assert_error(conn, 1064);
        }
        alter(
            conn,
            modern,
            prepared,
            "MODIFY c BIGINT DEFAULT (41 + 1), ALGORITHM=COPY",
        );
        assert_error(conn, 1064);
        retained_rows(conn, modern);
        query_ok(conn, "DROP TABLE copy_t");
    });
}
