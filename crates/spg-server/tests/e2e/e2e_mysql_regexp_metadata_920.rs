use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

#[test]
fn mysql_regexp_mixed_strings_report_the_operand_collations() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_chars");
    exec_ok(&mut s, "SET NAMES latin1");
    exec_ok(
        &mut s,
        "CREATE TABLE t (c varchar(9) COLLATE utf8mb4_bin, b varbinary(9))",
    );
    exec_ok(&mut s, "INSERT INTO t VALUES ('abc', X'616263')");
    for (sql, name, a, b) in [
        (
            "SELECT 'abc' REGEXP BINARY 'B'",
            "regexp_like",
            "latin1_swedish_ci",
            "binary",
        ),
        (
            "SELECT regexp_instr(c, X'62') FROM t",
            "regexp_instr",
            "utf8mb4_bin",
            "binary",
        ),
        (
            "SELECT regexp_substr(b, 'b') FROM t",
            "regexp_substr",
            "binary",
            "latin1_swedish_ci",
        ),
        (
            "SELECT regexp_replace(c, 'b', X'58') FROM t",
            "regexp_replace",
            "utf8mb4_bin",
            "binary",
        ),
    ] {
        let want = format!(
            "Character set '{a}' cannot be used in conjunction with '{b}' in call to {name}."
        );
        assert_eq!(err_of(&mut s, sql), (3995, "HY000".into(), want), "{sql}");
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT regexp_like(b, BINARY 'b'), regexp_instr(c, 'b'), regexp_like(NULL, X'62') FROM t",
        ),
        [vec![Some("1".into()), Some("2".into()), None]]
    );
}

#[test]
fn mysql_regexp_instr_reports_an_integer_even_when_null() {
    check_regex_integer_metadata(
        "SELECT regexp_instr('abc', NULL) AS n, regexp_instr('abc', 'b') AS p",
        21,
        2,
    );
}

#[test]
fn mysql_regexp_like_reports_a_single_digit_integer_even_when_null() {
    check_regex_integer_metadata(
        "SELECT regexp_like('abc', NULL) AS n, regexp_like('abc', 'B') AS p",
        1,
        1,
    );
    check_regex_integer_metadata("SELECT 'abc' RLIKE NULL AS n, 'abc' RLIKE 'q' AS p", 1, 0);
}

#[test]
fn mysql_negated_regexp_reports_a_single_digit_integer_even_when_null() {
    check_regex_integer_metadata(
        "SELECT 'a' NOT RLIKE NULL AS n, 'a' NOT REGEXP 'b' AS p",
        1,
        1,
    );
    check_regex_integer_metadata(
        "SELECT NOT regexp_like(NULL, 'b') AS n, NOT ('a' REGEXP 'b') AS p",
        1,
        1,
    );
}

#[test]
fn mysql_regexp_on_binary_literals_is_not_null() {
    check_regex_integer_metadata(
        "SELECT X'61' NOT REGEXP NULL AS n, X'61' REGEXP X'62' AS p",
        1,
        0,
    );
    check_regex_integer_metadata(
        "SELECT NOT regexp_like(NULL, X'62') AS n, X'61' NOT RLIKE X'62' AS p",
        1,
        1,
    );
}

#[test]
fn mysql_negated_regexp_read_from_a_derived_table_keeps_its_metadata() {
    use crate::e2e_mysqlwire_column_meta_920::defs;

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_negated_derived");
    exec_ok(
        &mut s,
        "CREATE TABLE t (c varchar(9) NOT NULL, b varbinary(9) NOT NULL, n varchar(9))",
    );
    exec_ok(&mut s, "INSERT INTO t VALUES ('abc', X'616263', NULL)");
    let sql = "SELECT d.x, d.y, d.v FROM (SELECT c NOT REGEXP 'b' AS x, \
               b NOT REGEXP X'62' AS y, n NOT REGEXP 'b' AS v FROM t) d";
    let flags = 0x01 | 0x20 | 0x80;
    let columns: Vec<_> = (defs(&mut s, sql).into_iter())
        .map(|(name, charset, len, ty, f, dec)| (name, charset, len, ty, f & flags, dec))
        .collect();
    assert_eq!(
        columns,
        [
            ("x".into(), 63, 1, 0x08, 0x81, 0),
            ("y".into(), 63, 1, 0x08, 0x81, 0),
            ("v".into(), 63, 1, 0x08, 0x80, 0),
        ]
    );
    assert_eq!(
        query_rows(&mut s, sql),
        [vec![Some("0".into()), Some("0".into()), None]]
    );
}

fn check_regex_integer_metadata(sql: &str, length: u32, value: u8) {
    use crate::e2e_mysqlwire_column_meta_920::{defs, parse_def};
    use crate::e2e_mysqlwire_query::{read_columns_eof, read_packet, write_packet};

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_types");
    let flags = 0x01 | 0x20 | 0x80;
    let check = |(name, charset, len, ty, actual_flags, dec), nullable: bool| {
        assert_eq!(
            (charset, len, ty, actual_flags & flags, dec),
            (63, length, 0x08, if nullable { 0x80 } else { 0x81 }, 0),
            "{name}"
        );
    };
    let columns = defs(&mut s, sql);
    assert_eq!(columns.len(), 2);
    check(columns[0].clone(), true);
    check(columns[1].clone(), false);

    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(&mut s, 0, &prepare);
    let (_, prepared) = read_packet(&mut s);
    assert_eq!(prepared[0], 0, "{prepared:?}");
    assert_eq!(&prepared[5..9], &[2, 0, 0, 0]);
    check(parse_def(&read_packet(&mut s).1), true);
    check(parse_def(&read_packet(&mut s).1), false);
    read_columns_eof(&mut s);

    let mut execute = vec![0x17];
    execute.extend_from_slice(&prepared[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(&mut s, 0, &execute);
    assert_eq!(read_packet(&mut s).1, [2]);
    check(parse_def(&read_packet(&mut s).1), true);
    check(parse_def(&read_packet(&mut s).1), false);
    read_columns_eof(&mut s);
    let (_, row) = read_packet(&mut s);
    assert_eq!(row, [0, 4, value, 0, 0, 0, 0, 0, 0, 0]);
    read_columns_eof(&mut s);
}

#[test]
fn mysql_regexp_instr_counts_binary_operands_in_bytes() {
    use crate::e2e_mysqlwire_query::{read_packet, read_rows, send_query};

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_binary_instr");
    exec_ok(&mut s, "CREATE TABLE t (b varbinary(9))");
    exec_ok(&mut s, "INSERT INTO t VALUES (X'61FF62FF')");
    send_query(
        &mut s,
        "SELECT regexp_instr(b, X'FF', 1, 2), regexp_instr(X'616263', X'62'), \
                regexp_instr(X'6142', X'62'), regexp_instr(X'6142', X'62', 1, 1, 0, 'i'), \
                regexp_instr(X'C3A962', X'62', 1, 1, 1), regexp_instr(X'', X'62') FROM t",
    );
    let (_, columns) = read_packet(&mut s);
    assert_ne!(
        columns[0],
        0xff,
        "{}",
        String::from_utf8_lossy(&columns[9..])
    );
    assert_eq!(columns, [6]);
    assert_eq!(
        read_rows(&mut s, &columns),
        [vec![
            Some("4".into()),
            Some("2".into()),
            Some("0".into()),
            Some("2".into()),
            Some("4".into()),
            Some("0".into()),
        ]]
    );
}

#[test]
fn mysql_regexp_instr_column_can_be_null_on_the_outer_join_side() {
    use crate::e2e_mysqlwire_column_meta_920::defs;

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_join");
    let sql = "SELECT d.p FROM (SELECT 1 AS id) a \
               LEFT JOIN (SELECT REGEXP_INSTR('abc', 'b') AS p) d ON a.id=0";
    let columns = defs(&mut s, sql);
    assert_eq!(columns.len(), 1);
    assert_eq!(columns[0].4 & 1, 0, "{columns:?}");
    assert_eq!(query_rows(&mut s, sql), [vec![None]]);
}

#[test]
fn mysql_regexp_refuses_mixing_declared_binary_null_with_text() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_declared_null");
    exec_ok(&mut s, "SET NAMES latin1");
    exec_ok(&mut s, "CREATE TABLE t (b varbinary(9), f binary(4))");
    exec_ok(&mut s, "INSERT INTO t VALUES (NULL, NULL)");
    for (sql, name) in [
        (
            "SELECT regexp_like(CAST(NULL AS BINARY), 'b')",
            "regexp_like",
        ),
        ("SELECT regexp_instr(b, 'b') FROM t", "regexp_instr"),
        (
            "SELECT regexp_like(CAST(f AS BINARY), 'b') FROM t",
            "regexp_like",
        ),
    ] {
        let message = format!(
            "Character set 'binary' cannot be used in conjunction with 'latin1_swedish_ci' in call to {name}."
        );
        assert_eq!(
            err_of(&mut s, sql),
            (3995, "HY000".into(), message),
            "{sql}"
        );
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT regexp_like(NULL, X'62'), regexp_like(f, 'b') FROM t"
        ),
        [vec![None, None]],
    );
}

#[test]
fn mysql_regexp_refuses_mixed_columns_without_reading_a_row() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_empty_source");
    exec_ok(
        &mut s,
        "CREATE TABLE t (b varbinary(9), c varchar(9) COLLATE utf8mb4_bin)",
    );
    for (sql, first, other) in [
        ("SELECT regexp_like(b, c) FROM t", "binary", "utf8mb4_bin"),
        (
            "SELECT regexp_like(t.c, t.b) FROM t WHERE 1=0",
            "utf8mb4_bin",
            "binary",
        ),
    ] {
        let message = format!(
            "Character set '{first}' cannot be used in conjunction with '{other}' in call to regexp_like."
        );
        assert_eq!(
            err_of(&mut s, sql),
            (3995, "HY000".into(), message),
            "{sql}"
        );
    }
    let rows = query_rows(&mut s, "SELECT regexp_like(b, X'62') FROM t");
    assert_eq!(rows, [] as [Vec<Option<String>>; 0]);
}

#[test]
fn mysql_regexp_rejects_mixed_collations_in_prepare() {
    use crate::e2e_mysqlwire_query::{err_parts, read_packet, write_packet};

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_prepare_collations");
    exec_ok(&mut s, "SET NAMES latin1");
    exec_ok(
        &mut s,
        "CREATE TABLE t (b varbinary(9), c varchar(9) COLLATE utf8mb4_bin)",
    );
    for (sql, name, first, other) in [
        (
            "SELECT regexp_replace(c, 'b', X'58') FROM t",
            "regexp_replace",
            "utf8mb4_bin",
            "binary",
        ),
        (
            "SELECT c FROM t WHERE 1=0 AND regexp_like(b, c)",
            "regexp_like",
            "binary",
            "utf8mb4_bin",
        ),
        (
            "SELECT CAST(NULL AS BINARY) RLIKE 'b'",
            "regexp_like",
            "binary",
            "latin1_swedish_ci",
        ),
    ] {
        let mut prepare = vec![0x16];
        prepare.extend_from_slice(sql.as_bytes());
        write_packet(&mut s, 0, &prepare);
        let message = format!(
            "Character set '{first}' cannot be used in conjunction with '{other}' in call to {name}."
        );
        assert_eq!(
            err_parts(&read_packet(&mut s).1),
            (3995, "HY000".into(), message),
            "{sql}"
        );
    }
}

#[test]
fn mysql_regexp_matches_a_fixed_binary_column_byte_by_byte() {
    use crate::e2e_mysqlwire_query::{
        read_columns_eof, read_packet, read_rows, send_query, write_packet,
    };

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_fixed_binary");
    exec_ok(&mut s, "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci");
    exec_ok(
        &mut s,
        "CREATE TABLE t (id int, f binary(4), p binary(8), q binary(1), g binary(4), \
         ci varchar(9) COLLATE utf8mb4_0900_ai_ci)",
    );
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES (1, X'61FF62FF', 'ab', 'b', X'C3A96200', 'B'), \
         (2, 'xyz', '^ab', 'x', X'E9620000', 'é')",
    );
    let row = |values: &[&str]| -> Vec<Option<String>> {
        values.iter().map(|v| Some((*v).to_owned())).collect()
    };
    for (sql, want) in [
        (
            "SELECT regexp_like(f, 'b'), f RLIKE 'b', f REGEXP 'y', regexp_instr(f, 'b'), \
             regexp_instr(f, '$'), regexp_instr(p, '$'), regexp_instr(p, '[^a-z^]'), \
             regexp_like(f, 'a.b'), regexp_like(f, 'B') FROM t ORDER BY id",
            vec![
                row(&["1", "1", "0", "3", "5", "9", "3", "1", "0"]),
                row(&["0", "0", "1", "0", "5", "9", "4", "0", "0"]),
            ],
        ),
        (
            "SELECT regexp_like('abc', q), 'abc' REGEXP q, regexp_instr('abcabc', q, 1, 2), \
             regexp_instr('xÿb', q), regexp_like('ab', p) FROM t ORDER BY id",
            vec![
                row(&["1", "1", "5", "4", "0"]),
                row(&["0", "0", "0", "1", "0"]),
            ],
        ),
        (
            "SELECT regexp_like(g, 'é'), regexp_like(g, ci), regexp_instr(g, 'b'), \
             regexp_like(g, 'B' COLLATE utf8mb4_0900_ai_ci), regexp_like(g, 'B', 'i') \
             FROM t ORDER BY id",
            vec![
                row(&["1", "0", "3", "1", "1"]),
                row(&["0", "1", "2", "1", "1"]),
            ],
        ),
        (
            "SELECT id FROM t WHERE regexp_like(f, 'b') OR 'xyz' REGEXP q ORDER BY id",
            vec![row(&["1"]), row(&["2"])],
        ),
        (
            "SELECT id FROM t WHERE regexp_instr(g, ci) > 0 ORDER BY id",
            vec![row(&["2"])],
        ),
    ] {
        send_query(&mut s, sql);
        let (_, columns) = read_packet(&mut s);
        assert_ne!(
            columns[0],
            0xff,
            "{sql}: {}",
            String::from_utf8_lossy(&columns)
        );
        assert_eq!(read_rows(&mut s, &columns), want, "{sql}");
    }
    let message = "Character set 'binary' cannot be used in conjunction with \
                   'utf8mb4_0900_ai_ci' in call to regexp_like.";
    assert_eq!(
        err_of(&mut s, "SELECT regexp_like(CAST(f AS BINARY), 'b') FROM t"),
        (3995, "HY000".into(), message.into())
    );

    let sql = "SELECT regexp_like(f, 'b'), regexp_instr(f, 'b') FROM t WHERE id = 1";
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(&mut s, 0, &prepare);
    let (_, prepared) = read_packet(&mut s);
    assert_eq!(prepared[0], 0, "{prepared:?}");
    read_packet(&mut s);
    read_packet(&mut s);
    read_columns_eof(&mut s);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&prepared[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(&mut s, 0, &execute);
    let (_, count) = read_packet(&mut s);
    assert_eq!(count, [2], "{}", String::from_utf8_lossy(&count));
    read_packet(&mut s);
    read_packet(&mut s);
    read_columns_eof(&mut s);
    let (_, row) = read_packet(&mut s);
    assert_eq!(row, [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0]);
    read_columns_eof(&mut s);
}
