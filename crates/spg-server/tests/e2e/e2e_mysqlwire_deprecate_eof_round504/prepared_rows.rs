use std::net::TcpStream;

use super::{
    CLIENT_DEPRECATE_EOF, CLIENT_PLUGIN_AUTH, CLIENT_PROTOCOL_41, CLIENT_SECURE_CONNECTION,
    auth_with, read_packet, send_query, spawn, write_packet,
};

fn connect(addr: &str, modern: bool) -> TcpStream {
    let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
    auth_with(addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 })
}

fn query_ok(s: &mut TcpStream, sql: &str) {
    send_query(s, sql);
    assert_eq!(read_packet(s).1[0], 0, "{sql}");
}

fn prepare(s: &mut TcpStream, sql: &str, modern: bool) -> u32 {
    let mut packet = vec![0x16];
    packet.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &packet);
    let ok = read_packet(s).1;
    assert_eq!(ok[0], 0, "{}", String::from_utf8_lossy(&ok));
    assert_eq!(&ok[5..9], &[1, 0, 1, 0]);
    assert_eq!(&ok[10..12], &[0, 0]);
    for _ in 0..2 {
        assert_eq!(read_packet(s).1[0], 3);
        if !modern {
            assert_eq!(read_packet(s).1[0], 0xfe);
        }
    }
    u32::from_le_bytes(ok[1..5].try_into().unwrap())
}

fn execute(s: &mut TcpStream, id: u32, binding: &[u8], modern: bool) -> (Vec<Option<i64>>, u16) {
    let mut packet = vec![0x17];
    packet.extend_from_slice(&id.to_le_bytes());
    packet.extend_from_slice(&[0, 1, 0, 0, 0]);
    packet.extend_from_slice(binding);
    write_packet(s, 0, &packet);
    let header = read_packet(s).1;
    assert_eq!(header, [1], "{}", String::from_utf8_lossy(&header));
    assert_eq!(read_packet(s).1[0], 3);
    if !modern {
        assert_eq!(read_packet(s).1[0], 0xfe);
    }
    let mut rows = Vec::new();
    loop {
        let packet = read_packet(s).1;
        if packet[0] == 0xfe {
            let start = if modern { 5 } else { 1 };
            let count = u16::from_le_bytes(packet[start..start + 2].try_into().unwrap());
            return (rows, count);
        }
        assert_eq!(packet[0], 0);
        let value = match packet[1] {
            4 => None,
            0 => Some(i64::from_le_bytes(packet[2..].try_into().unwrap())),
            nulls => panic!("unexpected binary row NULL map {nulls}"),
        };
        rows.push(value);
    }
}

fn assert_warnings(s: &mut TcpStream, modern: bool, messages: &[String]) {
    use crate::e2e_mysqlwire_stmt::read_lenenc_string;

    send_query(s, "SHOW WARNINGS");
    assert_eq!(read_packet(s).1, [3]);
    for _ in 0..3 {
        assert_eq!(read_packet(s).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(s).1[0], 0xfe);
    }
    for expected in messages {
        let row = read_packet(s).1;
        let (level, level_bytes) = read_lenenc_string(&row, 0);
        let (code, code_bytes) = read_lenenc_string(&row, level_bytes);
        let (message, _) = read_lenenc_string(&row, level_bytes + code_bytes);
        assert_eq!(level, b"Warning");
        assert_eq!(code, b"1292");
        assert_eq!(message, expected.as_bytes());
    }
    assert_eq!(read_packet(s).1[0], 0xfe);
}

fn assert_truncation_warnings(s: &mut TcpStream, modern: bool, input: &[&str]) {
    let messages: Vec<_> = input
        .iter()
        .map(|value| format!("Truncated incorrect DOUBLE value: '{value}'"))
        .collect();
    assert_warnings(s, modern, &messages);
}

#[test]
fn date_row_equality_uses_each_execution_bind_type() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = connect(&addr, modern);
        query_ok(
            &mut s,
            "CREATE TABLE eq_dates (id INT PRIMARY KEY, d DATE, b INT)",
        );
        query_ok(
            &mut s,
            "INSERT INTO eq_dates VALUES (1,'2026-01-02',1),(2,'2026-01-01',1),             (3,NULL,1),(4,'2026-01-01',NULL),(5,NULL,2)",
        );
        let jan1 = vec![Some(0), Some(1), None, None, Some(0)];
        let jan2 = vec![Some(1), Some(0), None, Some(0), Some(0)];
        let null = vec![None, None, None, None, Some(0)];
        for row_test in ["(d,b) = (?,1)", "(?,1) = (d,b)"] {
            let sql = format!("SELECT CAST({row_test} AS SIGNED) FROM eq_dates ORDER BY id");
            let id = prepare(&mut s, &sql, modern);
            for (prefix, bytes, want) in [
                (&[0, 1, 8, 0][..], &20260101i64.to_le_bytes()[..], &jan1),
                (&[0, 0], &20260102i64.to_le_bytes(), &jan2),
                (&[1, 0], &[], &null),
                (&[0, 1, 3, 0], &260101i32.to_le_bytes(), &jan1),
                (&[0, 1, 5, 0], &20260101.75f64.to_le_bytes(), &jan1),
                (&[0, 1, 246, 0], b"\x0b20260101.99", &jan1),
                (&[0, 1, 253, 0], b"\x0a2026-01-02", &jan2),
                (&[1, 1, 6, 0], &[], &null),
            ] {
                let binding = [prefix, bytes].concat();
                assert_eq!(execute(&mut s, id, &binding, modern), (want.clone(), 0));
            }
        }
        query_ok(&mut s, "DROP TABLE eq_dates");
    }
}

#[test]
fn invalid_date_row_bind_warns_once_when_read() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = connect(&addr, modern);
        send_query(
            &mut s,
            "SELECT __spg_mysql_invalid_date_row_bind(TRUE, 1, '-1')",
        );
        assert_eq!(read_packet(&mut s).1[0], 0xff);
        assert_warnings(&mut s, modern, &[]);
        query_ok(
            &mut s,
            "CREATE TABLE eq_dates (id INT PRIMARY KEY, d DATE, b INT)",
        );
        query_ok(
            &mut s,
            "INSERT INTO eq_dates VALUES (1,'2026-01-01',1),(2,'2026-01-01',1), \
             (3,NULL,1),(4,'2026-01-01',0)",
        );
        let negative = [&[0, 1, 8, 0][..], &(-1i64).to_le_bytes()].concat();
        let too_large = [&[0, 0][..], &99_991_231_235_960i64.to_le_bytes()].concat();
        let valid = [&[0, 0][..], &20_260_101i64.to_le_bytes()].concat();
        let large_double = [&[0, 1, 5, 0][..], &1e100f64.to_le_bytes()].concat();
        let negative_double = [&[0, 0][..], &(-2.5f64).to_le_bytes()].concat();
        for comparison in ["(d,b) = (?,1)", "(?,1) = (d,b)"] {
            let sql = format!("SELECT CAST({comparison} AS SIGNED) FROM eq_dates ORDER BY id");
            let id = prepare(&mut s, &sql, modern);
            let valid_rows = vec![Some(1), Some(1), None, Some(0)];
            let null_rows = vec![None, None, None, Some(0)];
            for (bind, value) in [
                (&negative, "-1"),
                (&too_large, "99991231235960"),
                (&large_double, "1e100"),
                (&negative_double, "-2.5"),
                (&negative, "-1"),
            ] {
                assert_eq!(execute(&mut s, id, bind, modern), (null_rows.clone(), 1));
                assert_warnings(
                    &mut s,
                    modern,
                    &[format!("Incorrect datetime value: '{value}'")],
                );
            }
            assert_eq!(execute(&mut s, id, &valid, modern), (valid_rows, 0));
            assert_warnings(&mut s, modern, &[]);
            assert_eq!(execute(&mut s, id, &[1, 0], modern), (null_rows, 0));
            assert_warnings(&mut s, modern, &[]);
        }
        for (comparison, filter, rows, count) in [
            ("(d,b) = (?,1)", "id = 0", vec![], 0),
            ("(d,b) = (?,1)", "id = 3", vec![None], 0),
            ("(?,1) = (d,b)", "id = 3", vec![None], 1),
            ("(d,b) = (?,1)", "id = 4", vec![Some(0)], 1),
            ("(b,d) = (1,?)", "id = 4", vec![Some(0)], 0),
        ] {
            let sql = format!("SELECT CAST({comparison} AS SIGNED) FROM eq_dates WHERE {filter}");
            let id = prepare(&mut s, &sql, modern);
            assert_eq!(execute(&mut s, id, &negative, modern), (rows, count));
            let messages = vec!["Incorrect datetime value: '-1'".to_string(); usize::from(count)];
            assert_warnings(&mut s, modern, &messages);
        }
        query_ok(&mut s, "DROP TABLE eq_dates");
    }
}

#[test]
fn null_row_bound_warnings_require_an_earlier_numeric_execution() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let mut s = connect(&addr, modern);
        query_ok(
            &mut s,
            "CREATE TABLE cmp_text (id INT PRIMARY KEY, v VARCHAR(10), b INT)",
        );
        query_ok(
            &mut s,
            "INSERT INTO cmp_text VALUES (1,'1abc',1),(2,'01',1),(3,NULL,1),(4,'abc',1)",
        );
        for (left, right) in [("(v,b)", "(?,(SELECT 1))"), ("(?,(SELECT 1))", "(v,b)")] {
            let op = if left.starts_with("(v") { ">=" } else { "<=" };
            let sql =
                format!("SELECT CAST({left} {op} {right} AS SIGNED) FROM cmp_text ORDER BY id");
            let id = prepare(&mut s, &sql, modern);
            let null = vec![None; 4];
            for binding in [&[1, 1, 6, 0][..], &[1, 1, 8, 0], &[1, 0]] {
                assert_eq!(execute(&mut s, id, binding, modern), (null.clone(), 0));
                assert_truncation_warnings(&mut s, modern, &[]);
            }
            let number = [0, 1, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0];
            assert_eq!(
                execute(&mut s, id, &number, modern),
                (vec![Some(1), Some(1), None, Some(0)], 2)
            );
            let warnings: &[&str] = if op == ">=" { &["1abc", "abc"] } else { &[] };
            for binding in [&[1, 0][..], &[1, 1, 8, 0], &[1, 1, 6, 0]] {
                assert_eq!(
                    execute(&mut s, id, binding, modern),
                    (null.clone(), warnings.len() as u16)
                );
                assert_truncation_warnings(&mut s, modern, warnings);
            }
        }
        let id = prepare(
            &mut s,
            "SELECT CAST((id,v) >= (1,?) AS SIGNED) FROM cmp_text ORDER BY id",
            modern,
        );
        let number = [0, 1, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(execute(&mut s, id, &number, modern), (vec![Some(1); 4], 1));
        assert_eq!(
            execute(&mut s, id, &[1, 0], modern),
            (vec![None, Some(1), Some(1), Some(1)], 1)
        );
        assert_truncation_warnings(&mut s, modern, &["1abc"]);
        query_ok(&mut s, "DROP TABLE cmp_text");
    }
}

#[path = "prepared_rows/retyping.rs"]
mod retyping;
