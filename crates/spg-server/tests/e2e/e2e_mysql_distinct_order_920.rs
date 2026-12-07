use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, err_parts, exec_ok, query_rows, read_packet, read_rows, send_query,
    spawn, write_packet,
};

#[test]
fn mysql_distinct_orders_by_expressions_of_selected_columns() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    exec_ok(
        &mut conn,
        "CREATE TABLE t (id int PRIMARY KEY, s varchar(20) COLLATE utf8mb4_bin)",
    );
    exec_ok(
        &mut conn,
        "INSERT INTO t VALUES (1, 'Z'), (2, 'a'), (3, 'B'), (4, 'a'), (5, NULL), (6, NULL)",
    );
    let expected = [None, Some("a"), Some("B"), Some("Z")];
    for sql in [
        "SELECT DISTINCT s FROM t ORDER BY lower(s)",
        "SELECT DISTINCT t.s FROM t ORDER BY lower(s)",
        "SELECT DISTINCT s FROM t AS src ORDER BY lower(src.s)",
        "SELECT DISTINCT s AS x FROM t ORDER BY lower(x)",
        "SELECT DISTINCT s FROM t ORDER BY s COLLATE utf8mb4_0900_ai_ci",
    ] {
        let rows = query_rows(&mut conn, sql);
        assert_eq!(
            rows.iter().map(|row| row[0].as_deref()).collect::<Vec<_>>(),
            expected,
            "{sql}"
        );
    }
    assert_eq!(
        query_rows(
            &mut conn,
            "SELECT DISTINCT s FROM t ORDER BY lower(s) DESC LIMIT 2"
        ),
        [vec![Some("Z".to_string())], vec![Some("B".to_string())]]
    );
}

#[test]
fn mysql_distinct_rejects_unselected_source_columns_during_prepare() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    for sql in [
        "CREATE DATABASE distinct_db",
        "USE distinct_db",
        "CREATE TABLE t (s varchar(20), other int)",
    ] {
        exec_ok(&mut conn, sql);
    }
    for (sql, position, column) in [
        ("SELECT DISTINCT s FROM t ORDER BY other", 1, "other"),
        (
            "SELECT DISTINCT s FROM t ORDER BY lower(s), other",
            2,
            "other",
        ),
        ("SELECT DISTINCT lower(s) FROM t ORDER BY s", 1, "s"),
        (
            "SELECT DISTINCT s COLLATE utf8mb4_bin FROM t ORDER BY s",
            1,
            "s",
        ),
    ] {
        let want = (
            3065,
            "HY000".to_string(),
            format!(
                "Expression #{position} of ORDER BY clause is not in SELECT list, references column 'distinct_db.t.{column}' which is not in SELECT list; this is incompatible with DISTINCT"
            ),
        );
        assert_eq!(err_of(&mut conn, sql), want, "{sql}");
        let mut prepare = vec![0x16];
        prepare.extend_from_slice(sql.as_bytes());
        write_packet(&mut conn, 0, &prepare);
        assert_eq!(err_parts(&read_packet(&mut conn).1), want, "{sql}");
    }
}

#[test]
fn mysql_distinct_deduplication_uses_the_projection_collation() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    exec_ok(
        &mut conn,
        "CREATE TABLE t (id int PRIMARY KEY, s varchar(20) COLLATE utf8mb4_0900_ai_ci)",
    );
    exec_ok(
        &mut conn,
        "INSERT INTO t VALUES (1, 'a'), (2, 'A'), (3, 'B'), (4, NULL)",
    );
    let folded = query_rows(
        &mut conn,
        "SELECT DISTINCT s FROM t ORDER BY s COLLATE utf8mb4_bin",
    );
    assert_eq!(folded.len(), 3);
    assert_eq!(folded[0], [None]);
    let text = |index: usize| folded[index][0].as_deref().unwrap();
    assert!(text(1) < text(2), "binary sort order");
    let mut values = [text(1).to_ascii_lowercase(), text(2).to_ascii_lowercase()];
    values.sort();
    assert_eq!(values, ["a", "b"]);
    for sql in [
        "SELECT DISTINCT s COLLATE utf8mb4_bin FROM t ORDER BY s COLLATE utf8mb4_bin",
        "SELECT DISTINCT s COLLATE utf8mb4_bin AS x FROM t ORDER BY x",
        "SELECT DISTINCT s COLLATE utf8mb4_bin FROM t ORDER BY 1",
    ] {
        let rows = query_rows(&mut conn, sql);
        assert_eq!(
            rows.iter().map(|row| row[0].as_deref()).collect::<Vec<_>>(),
            [None, Some("A"), Some("B"), Some("a")],
            "{sql}"
        );
    }
}

pub(super) fn create_join_sources(conn: &mut std::net::TcpStream) {
    for sql in [
        "CREATE DATABASE join_distinct",
        "USE join_distinct",
        "CREATE TABLE t (id int PRIMARY KEY, s varchar(20) COLLATE utf8mb4_bin, other int)",
        "CREATE TABLE u (id int PRIMARY KEY, s varchar(20) COLLATE utf8mb4_bin, extra int)",
        "INSERT INTO t VALUES (1, 'Z', 7), (2, 'a', 2), (3, 'B', 3), (4, 'a', 4), (5, NULL, 5), (6, NULL, 6)",
        "INSERT INTO u VALUES (1, 'g', 1), (2, 'C', 2), (3, 'p', 3), (4, 'C', 4), (5, NULL, 5)",
    ] {
        exec_ok(conn, sql);
    }
}

#[test]
fn mysql_distinct_join_sorts_by_selected_sources() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    let ascending = &[None, Some("a"), Some("B"), Some("Z")];
    let inner = "FROM t AS l JOIN u AS r ON l.id = r.id";
    for (select, from, order, expected) in [
        ("l.s", inner, "lower(l.s)", ascending.as_slice()),
        ("l.s AS k", inner, "lower(k)", ascending.as_slice()),
        (
            "l.s",
            inner,
            "l.s COLLATE utf8mb4_0900_ai_ci",
            ascending.as_slice(),
        ),
        (
            "l.s",
            inner,
            "lower(l.s) DESC LIMIT 2",
            &[Some("Z"), Some("B")],
        ),
        ("l.other", inner, "abs(other) DESC LIMIT 1", &[Some("7")]),
        (
            "lower(l.s)",
            inner,
            "lower(l.s)",
            &[None, Some("a"), Some("b"), Some("z")],
        ),
        (
            "r.s",
            "FROM t AS l LEFT JOIN u AS r ON l.id = r.id",
            "lower(r.s) DESC",
            &[Some("p"), Some("g"), Some("C"), None],
        ),
    ] {
        let sql = format!("SELECT DISTINCT {select} {from} ORDER BY {order}");
        send_query(&mut conn, &sql);
        let (_, header) = read_packet(&mut conn);
        assert_eq!(header, [1], "{sql}: {}", String::from_utf8_lossy(&header));
        let rows = read_rows(&mut conn, &header);
        assert_eq!(
            rows.iter().map(|row| row[0].as_deref()).collect::<Vec<_>>(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn mysql_distinct_join_checks_source_identity_during_prepare() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    for (select, right, order, position, column) in [
        ("l.s", "u", "lower(r.s)", 1, "r.s"),
        ("r.s", "u", "lower(l.s)", 1, "l.s"),
        ("l.s", "u", "lower(l.s), abs(r.extra)", 2, "r.extra"),
        ("l.s", "t", "lower(r.s)", 1, "r.s"),
    ] {
        let sql = format!(
            "SELECT DISTINCT {select} FROM t AS l JOIN {right} AS r ON l.id = r.id ORDER BY {order}"
        );
        let want = (
            3065,
            "HY000".to_string(),
            format!(
                "Expression #{position} of ORDER BY clause is not in SELECT list, references column 'join_distinct.{column}' which is not in SELECT list; this is incompatible with DISTINCT"
            ),
        );
        assert_eq!(err_of(&mut conn, &sql), want, "{sql}");
        let mut prepare = vec![0x16];
        prepare.extend_from_slice(sql.as_bytes());
        write_packet(&mut conn, 0, &prepare);
        assert_eq!(err_parts(&read_packet(&mut conn).1), want, "{sql}");
    }
}

#[test]
fn mysql_distinct_join_resolves_order_names_before_checking_selection() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    for (select, order, expected) in [
        ("abs(other)", "abs(l.other) DESC LIMIT 1", "7"),
        ("abs(l.other)", "abs(other) DESC LIMIT 1", "7"),
        ("l.s", "s DESC LIMIT 1", "a"),
        ("l.s", "l.s COLLATE utf8mb4_bin DESC LIMIT 1", "a"),
    ] {
        let sql = format!(
            "SELECT DISTINCT {select} FROM t AS l JOIN u AS r ON l.id = r.id ORDER BY {order}"
        );
        send_query(&mut conn, &sql);
        let (_, header) = read_packet(&mut conn);
        assert_eq!(header, [1], "{sql}: {}", String::from_utf8_lossy(&header));
        assert_eq!(
            read_rows(&mut conn, &header),
            [vec![Some(expected.into())]],
            "{sql}"
        );
    }
    for (select, order, errno, state, message) in [
        (
            "l.s",
            "lower(s)",
            1052,
            "23000",
            "Column 's' in order clause is ambiguous",
        ),
        (
            "l.s",
            "lower(bad.s)",
            1054,
            "42S22",
            "Unknown column 'bad.s' in 'order clause'",
        ),
        (
            "l.*",
            "lower(r.s)",
            3065,
            "HY000",
            "Expression #1 of ORDER BY clause is not in SELECT list, references column 'join_distinct.r.s' which is not in SELECT list; this is incompatible with DISTINCT",
        ),
        (
            "l.s AS extra",
            "lower(extra)",
            3065,
            "HY000",
            "Expression #1 of ORDER BY clause is not in SELECT list, references column 'join_distinct.r.extra' which is not in SELECT list; this is incompatible with DISTINCT",
        ),
    ] {
        let sql = format!(
            "SELECT DISTINCT {select} FROM t AS l JOIN u AS r ON l.id = r.id ORDER BY {order}"
        );
        let want = (errno, state.to_string(), message.to_string());
        assert_eq!(err_of(&mut conn, &sql), want, "{sql}");
        let mut prepare = vec![0x16];
        prepare.extend_from_slice(sql.as_bytes());
        write_packet(&mut conn, 0, &prepare);
        assert_eq!(err_parts(&read_packet(&mut conn).1), want, "{sql}");
    }
}

#[test]
fn mysql_distinct_join_sorts_by_nested_computed_aliases() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    for (select, join, order, expected) in [
        (
            "lower(l.s) AS k",
            "JOIN",
            "concat(k, '!') DESC",
            [Some("z"), Some("b"), Some("a"), None],
        ),
        (
            "lower(r.s) AS k",
            "LEFT JOIN",
            "concat(k, '!') DESC",
            [Some("p"), Some("g"), Some("c"), None],
        ),
        (
            "concat(l.s, '') COLLATE utf8mb4_bin AS k",
            "JOIN",
            "concat(k, '!')",
            [None, Some("B"), Some("Z"), Some("a")],
        ),
        (
            "concat(l.s, '') COLLATE utf8mb4_bin AS k",
            "JOIN",
            "CASE WHEN k IS NULL THEN '' ELSE k END",
            [None, Some("B"), Some("Z"), Some("a")],
        ),
    ] {
        let sql = format!(
            "SELECT DISTINCT {select} FROM t AS l {join} u AS r ON l.id = r.id ORDER BY {order}"
        );
        send_query(&mut conn, &sql);
        let (_, header) = read_packet(&mut conn);
        assert_eq!(header, [1], "{sql}: {}", String::from_utf8_lossy(&header));
        let rows = read_rows(&mut conn, &header);
        assert_eq!(
            rows.iter().map(|row| row[0].as_deref()).collect::<Vec<_>>(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn mysql_distinct_join_prepares_sort_by_nested_computed_alias() {
    use crate::e2e_mysqlwire_query::{is_result_eof, read_columns_eof};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    send_prepare(
        &mut conn,
        "SELECT DISTINCT lower(r.s) AS k FROM t AS l LEFT JOIN u AS r ON l.id = r.id ORDER BY concat(k, '!') DESC",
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
        b"\0\x04",
    ] {
        assert_eq!(read_packet(&mut conn).1, row);
    }
    assert!(is_result_eof(&read_packet(&mut conn).1));
}

#[test]
fn mysql_distinct_join_prefers_sources_then_the_first_nested_alias() {
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    create_join_sources(&mut conn);
    let from = "FROM t AS l JOIN u AS r ON l.id = r.id";
    for (select, order, expected) in [
        ("l.other + 1 AS k, -l.other AS k", "-k", Some("8")),
        ("lower(l.s) AS extra, r.extra", "abs(extra) DESC", None),
    ] {
        let sql = format!("SELECT DISTINCT {select} {from} ORDER BY {order} LIMIT 1");
        send_query(&mut conn, &sql);
        let (_, header) = read_packet(&mut conn);
        assert_eq!(header, [2], "{sql}: {}", String::from_utf8_lossy(&header));
        assert_eq!(read_rows(&mut conn, &header)[0][0].as_deref(), expected);
    }
    for (select, order, want) in [
        (
            "lower(l.s) AS k",
            "concat(k, r.extra)",
            (
                3065,
                "HY000",
                "Expression #1 of ORDER BY clause is not in SELECT list, references column 'join_distinct.r.extra' which is not in SELECT list; this is incompatible with DISTINCT",
            ),
        ),
        (
            "lower(l.s) AS extra",
            "concat(extra, '!')",
            (
                3065,
                "HY000",
                "Expression #1 of ORDER BY clause is not in SELECT list, references column 'join_distinct.r.extra' which is not in SELECT list; this is incompatible with DISTINCT",
            ),
        ),
        (
            "lower(l.s) AS s",
            "concat(s, '!')",
            (1052, "23000", "Column 's' in order clause is ambiguous"),
        ),
        (
            "lower(l.s) AS k",
            "concat(r.k, '!')",
            (1054, "42S22", "Unknown column 'r.k' in 'order clause'"),
        ),
    ] {
        let sql = format!("SELECT DISTINCT {select} {from} ORDER BY {order}");
        let want = (want.0, want.1.to_string(), want.2.to_string());
        assert_eq!(err_of(&mut conn, &sql), want, "{sql}");
        crate::e2e_mysqlwire_stmt::send_prepare(&mut conn, &sql);
        assert_eq!(err_parts(&read_packet(&mut conn).1), want, "{sql}");
    }
}
