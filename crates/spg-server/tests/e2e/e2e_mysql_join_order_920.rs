use crate::e2e_mysql_distinct_order_920::create_join_sources;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, read_packet, read_rows, send_query, spawn, write_packet,
};

fn sorted_rows(conn: &mut std::net::TcpStream, sql: &str, columns: u8) -> Vec<Vec<Option<String>>> {
    send_query(conn, sql);
    let (_, header) = read_packet(conn);
    assert_eq!(
        header,
        [columns],
        "{sql}: {}",
        String::from_utf8_lossy(&header)
    );
    read_rows(conn, &header)
}

#[test]
fn mysql_join_sorts_by_nested_projection_aliases() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    let join = "FROM t AS l JOIN u AS r ON l.id = r.id";
    let left_join = "FROM t AS l LEFT JOIN u AS r ON l.id = r.id";
    for (select, from, order, expected) in [
        (
            "l.id, lower(l.s) AS k",
            join,
            "concat(k, '!') DESC, l.id",
            &[
                ("1", Some("z")),
                ("3", Some("b")),
                ("2", Some("a")),
                ("4", Some("a")),
                ("5", None),
            ][..],
        ),
        (
            "l.id, lower(r.s) AS k",
            left_join,
            "ifnull(k, 'zz') DESC, l.id",
            &[
                ("5", None),
                ("6", None),
                ("3", Some("p")),
                ("1", Some("g")),
                ("2", Some("c")),
                ("4", Some("c")),
            ],
        ),
        (
            "l.id, l.other + 1 AS k",
            join,
            "-k, l.id LIMIT 2 OFFSET 1",
            &[("5", Some("6")), ("4", Some("5"))],
        ),
        (
            "l.id, concat(l.s, '') COLLATE utf8mb4_bin AS k",
            join,
            "concat(k, '!'), l.id",
            &[
                ("5", None),
                ("3", Some("B")),
                ("1", Some("Z")),
                ("2", Some("a")),
                ("4", Some("a")),
            ],
        ),
        (
            "l.id, l.s AS k",
            join,
            "concat(k, r.extra), r.extra DESC, l.id",
            &[
                ("5", None),
                ("3", Some("B")),
                ("1", Some("Z")),
                ("2", Some("a")),
                ("4", Some("a")),
            ],
        ),
    ] {
        let sql = format!("SELECT {select} {from} ORDER BY {order}");
        let rows = sorted_rows(&mut conn, &sql, 2);
        let actual: Vec<_> = rows
            .iter()
            .map(|r| (r[0].as_deref().unwrap(), r[1].as_deref()))
            .collect();
        assert_eq!(actual, expected, "{sql}");
    }
}

#[test]
fn mysql_join_prepares_sort_by_nested_projection_alias() {
    use crate::e2e_mysqlwire_query::{is_result_eof, read_columns_eof};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    send_prepare(
        &mut conn,
        "SELECT lower(r.s) AS k FROM t AS l LEFT JOIN u AS r ON l.id = r.id ORDER BY concat(k, '!') DESC, l.id",
    );
    let (id, cols, params) = read_prepare_ok(&mut conn);
    assert_eq!((cols, params), (1, 0));
    let mut payload = vec![0x17];
    payload.extend_from_slice(&id.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut conn, 0, &payload);
    assert_eq!(read_packet(&mut conn).1, [1]);
    read_packet(&mut conn);
    read_columns_eof(&mut conn);
    for row in [
        b"\0\0\x01p".as_slice(),
        b"\0\0\x01g",
        b"\0\0\x01c",
        b"\0\0\x01c",
        b"\0\x04",
        b"\0\x04",
    ] {
        assert_eq!(read_packet(&mut conn).1, row);
    }
    assert!(is_result_eof(&read_packet(&mut conn).1));
}

#[test]
fn mysql_join_sorts_nested_names_by_input_before_projection() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    let from = "FROM t AS l JOIN u AS r ON l.id = r.id";
    for (select, order, columns, expected) in [
        (
            "l.id, lower(l.s) AS extra",
            "concat(extra, '!') DESC, l.id",
            2,
            "5",
        ),
        ("l.id, lower(l.s) AS extra", "extra DESC, l.id", 2, "1"),
        ("l.id, l.other + 1 AS k, -l.other AS k", "-k, l.id", 3, "1"),
        ("l.id, lower(l.s)", "concat(lower(l.s), '!'), l.id", 2, "5"),
    ] {
        let sql = format!("SELECT {select} {from} ORDER BY {order} LIMIT 1");
        assert_eq!(
            sorted_rows(&mut conn, &sql, columns)[0][0].as_deref(),
            Some(expected),
            "{sql}"
        );
    }
    for name in ["l.k", "missing"] {
        let sql = format!("SELECT lower(l.s) AS k {from} ORDER BY concat({name}, '!')");
        let expected = (
            1054,
            "42S22".to_string(),
            format!("Unknown column '{name}' in 'order clause'"),
        );
        assert_eq!(err_of(&mut conn, &sql), expected, "{sql}");
    }
}

fn binary_concat_fixture(conn: &mut std::net::TcpStream) {
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, s VARCHAR(20) COLLATE utf8mb4_bin)",
        "CREATE TABLE u (id INT PRIMARY KEY)",
        "INSERT INTO t VALUES (1,'Z'),(2,'a'),(3,'B'),(4,'a'),(5,NULL),(6,'b'),(7,'A'),(8,NULL)",
        "INSERT INTO u VALUES (1),(2),(3),(4),(5),(6),(7)",
    ] {
        send_query(conn, sql);
        let (_, packet) = read_packet(conn);
        assert_eq!(packet[0], 0, "{sql}: {packet:?}");
    }
}

fn sorted_ids(conn: &mut std::net::TcpStream, sql: &str) -> Vec<u8> {
    sorted_rows(conn, sql, 1)
        .iter()
        .map(|row| row[0].as_deref().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn mysql_join_concat_uses_binary_source_order() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_concat_fixture(&mut conn);

    for expression in ["concat(l.s,'!')", "concat(s,'!')", "concat('!',l.s)"] {
        let sql = format!("SELECT l.id FROM t l JOIN u r ON l.id=r.id ORDER BY {expression},l.id");
        assert_eq!(sorted_ids(&mut conn, &sql), [5, 7, 3, 1, 2, 4, 6], "{sql}");
    }
}

#[test]
fn mysql_inner_join_concat_uses_binary_order_before_limit() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_concat_fixture(&mut conn);

    let sql =
        "SELECT l.id FROM t l JOIN u r ON l.id=r.id ORDER BY concat(l.s,'!'),l.id LIMIT 4 OFFSET 1";
    assert_eq!(sorted_ids(&mut conn, sql), [7, 3, 1, 2]);
}

#[test]
fn mysql_left_join_concat_prepared_sort_pads_binary_collation() {
    use crate::e2e_mysqlwire_query::{is_result_eof, read_columns_eof};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_concat_fixture(&mut conn);

    let update = "UPDATE t SET s='A ' WHERE id=3";
    send_query(&mut conn, update);
    let (_, packet) = read_packet(&mut conn);
    assert_eq!(packet[0], 0, "{update}: {packet:?}");

    send_prepare(
        &mut conn,
        "SELECT l.s FROM t l LEFT JOIN u r ON l.id=r.id ORDER BY concat('!',l.s),l.id,r.id",
    );
    let (id, cols, params) = read_prepare_ok(&mut conn);
    assert_eq!((cols, params), (1, 0));
    let mut payload = vec![0x17];
    payload.extend_from_slice(&id.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut conn, 0, &payload);
    assert_eq!(read_packet(&mut conn).1, [1]);
    read_packet(&mut conn);
    read_columns_eof(&mut conn);
    for row in [
        b"\0\x04".as_slice(),
        b"\0\x04",
        b"\0\0\x02A ",
        b"\0\0\x01A",
        b"\0\0\x01Z",
        b"\0\0\x01a",
        b"\0\0\x01a",
        b"\0\0\x01b",
    ] {
        assert_eq!(read_packet(&mut conn).1, row);
    }
    assert!(is_result_eof(&read_packet(&mut conn).1));
}

#[test]
fn mysql_join_concat_respects_explicit_collation() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_concat_fixture(&mut conn);

    let base = "SELECT l.id FROM t l JOIN u r ON l.id=r.id ORDER BY concat(l.s,'!')";
    for (name, expected) in [
        ("utf8mb4_bin", [5, 7, 3, 1, 2, 4, 6]),
        ("utf8mb4_0900_ai_ci", [5, 2, 4, 7, 3, 6, 1]),
    ] {
        let sql = format!("{base} COLLATE {name},l.id");
        assert_eq!(sorted_ids(&mut conn, &sql), expected, "{sql}");
    }
}

fn binary_column_fixture(conn: &mut std::net::TcpStream) {
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, s VARCHAR(20) COLLATE utf8mb4_bin)",
        "CREATE TABLE u (id INT PRIMARY KEY, extra INT)",
        "INSERT INTO t VALUES (1,'Z'),(2,'a'),(3,'A '),(4,'A'),(5,NULL),(6,'b'),(7,'B'),(8,'A')",
        "INSERT INTO u VALUES (1,20),(2,10),(3,40),(4,30),(5,50),(6,60),(7,70)",
    ] {
        send_query(conn, sql);
        let (_, packet) = read_packet(conn);
        assert_eq!(packet[0], 0, "{sql}: {packet:?}");
    }
}

#[test]
fn mysql_join_binary_column_respects_projection_names() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_column_fixture(&mut conn);

    for (order, expected) in [("l.s", [5, 3, 4, 7, 1, 2, 6]), ("s", [2, 1, 4, 3, 5, 6, 7])] {
        let sql = format!(
            "SELECT l.id,r.extra AS s FROM t l JOIN u r ON l.id=r.id ORDER BY {order},l.id"
        );
        let rows = sorted_rows(&mut conn, &sql, 2);
        let ids: Vec<u8> = rows
            .iter()
            .map(|row| row[0].as_ref().unwrap().parse().unwrap())
            .collect();
        assert_eq!(ids, expected, "{sql}");
    }
}

#[test]
fn mysql_inner_join_binary_column_sorts_before_limit() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_column_fixture(&mut conn);

    for key in ["l.s", "s"] {
        let sql = format!(
            "SELECT l.id,r.extra FROM t l JOIN u r ON l.id=r.id ORDER BY {key},l.id LIMIT 4 OFFSET 1"
        );
        let rows = sorted_rows(&mut conn, &sql, 2);
        let ids: Vec<u8> = rows
            .iter()
            .map(|row| row[0].as_ref().unwrap().parse().unwrap())
            .collect();
        assert_eq!(ids, [3, 4, 7, 1], "{sql}");
    }
}

#[test]
fn mysql_left_join_binary_column_pads_prepared_distinct_order() {
    use crate::e2e_mysqlwire_query::{is_result_eof, read_columns_eof};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    binary_column_fixture(&mut conn);
    send_prepare(
        &mut conn,
        "SELECT DISTINCT l.id,l.s AS k,r.extra FROM t l LEFT JOIN u r ON l.id=r.id ORDER BY k,l.id LIMIT 5 OFFSET 1",
    );
    let (id, cols, params) = read_prepare_ok(&mut conn);
    assert_eq!((cols, params), (3, 0));
    let mut payload = vec![0x17];
    payload.extend_from_slice(&id.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut conn, 0, &payload);
    assert_eq!(read_packet(&mut conn).1, [3]);
    for _ in 0..3 {
        read_packet(&mut conn);
    }
    read_columns_eof(&mut conn);
    for expected in [3, 4, 8, 7, 1] {
        let (_, row) = read_packet(&mut conn);
        assert_eq!(u32::from_le_bytes(row[2..6].try_into().unwrap()), expected);
    }
    assert!(is_result_eof(&read_packet(&mut conn).1));
}
