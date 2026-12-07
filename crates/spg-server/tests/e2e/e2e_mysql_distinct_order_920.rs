use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, err_parts, exec_ok, query_rows, read_packet, spawn, write_packet,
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
