//! 9.2.0 — a PostgreSQL client that has set `sql_mode` speaks MySQL's
//! dialect, and still reads no MySQL zero date: each way to one is 22008,
//! none closes the connection.

use crate::e2e_error_position_900::query;
use crate::e2e_mysql_zero_dates_pg_920::{DATE, extended, outcome, server};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const MODES: [&str; 3] = [
    "SET sql_mode = ''",
    "SET sql_mode = 'TRADITIONAL'",
    "SELECT set_config('sql_mode', '', false)",
];

#[test]
fn no_sql_mode_lets_one_out_of_a_row() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    for mode in MODES {
        ok(&mut pg, mode);
        for sql in [
            "SELECT d FROM z",
            "SELECT d FROM z ORDER BY id",
            "WITH w AS (SELECT * FROM z) SELECT d FROM w",
            "SELECT (SELECT d FROM z WHERE id = 2) AS d",
            "SELECT 1; SELECT d FROM z ORDER BY id",
        ] {
            let (_, e, _) = outcome(&query(&mut pg, sql));
            assert_eq!(e.as_deref(), Some(DATE), "{mode}: {sql}");
        }
        for (formats, max_rows) in [(&[][..], 0), (&[], 1), (&[1], 0), (&[1], 1)] {
            for sql in ["SELECT d FROM z ORDER BY id", "SELECT d FROM z"] {
                let (_, e, done) = extended(&mut pg, sql, formats, max_rows);
                let got = (e.as_deref(), done);
                assert_eq!(
                    got,
                    (Some(DATE), false),
                    "{mode}: {formats:?} {max_rows} {sql}"
                );
            }
        }
        ok(&mut pg, "BEGIN");
        assert_eq!(q(&mut pg, "SELECT d FROM z").expect_err("in a block"), DATE);
        assert!(q(&mut pg, "SELECT 1").unwrap_err().starts_with("25P02"));
        ok(&mut pg, "ROLLBACK");
        ok(&mut pg, "BEGIN");
        ok(&mut pg, "DECLARE c CURSOR FOR SELECT d FROM z ORDER BY id");
        assert_eq!(ok(&mut pg, "FETCH 1 FROM c"), ["2020-01-02"]);
        assert_eq!(q(&mut pg, "FETCH 1 FROM c").expect_err("FETCH"), DATE);
        ok(&mut pg, "ROLLBACK");
        assert_eq!(ok(&mut pg, "SELECT count(d) FROM z"), ["3"], "{mode}");
    }
}

#[test]
fn no_sql_mode_lets_one_out_of_a_copy() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    let file = dir.join("z.out");
    let file = file.display();
    for mode in MODES {
        ok(&mut pg, mode);
        for sql in [
            "COPY z (id, d) TO STDOUT".to_string(),
            "COPY (SELECT id, d FROM z ORDER BY id) TO STDOUT".to_string(),
            format!("COPY z (id, d) TO '{file}'"),
            format!("COPY (SELECT d FROM z) TO '{file}'"),
        ] {
            let msgs = query(&mut pg, &sql);
            let (_, e, done) = outcome(&msgs);
            assert_eq!((e.as_deref(), done), (Some(DATE), false), "{mode}: {sql}");
            assert!(!msgs.iter().any(|m| m.ty == b'H'), "{mode}: {sql}");
        }
        assert_eq!(ok(&mut pg, "SELECT 41 + 1"), ["42"], "{mode}");
    }
}

#[test]
fn no_sql_mode_lets_one_out_as_text() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    for mode in MODES {
        ok(&mut pg, mode);
        for item in [
            "d::text",
            "CAST(d AS CHAR)",
            "concat(d, '/')",
            "concat_ws(',', d, dt)",
            "date_format(d, '%Y-%m-%d')",
            "hex(d)",
            "json_array(d)",
            "json_object('d', d)",
            "group_concat(d)",
            "json_arrayagg(d)",
            "upper(d)",
            "replace(dt, '-', '/')",
            "date(dt)",
            "z::text",
        ] {
            let sql = format!("SELECT {item} FROM z WHERE id = 2");
            let e = q(&mut pg, &sql).expect_err(&sql);
            assert!(e.starts_with("22008 MySQL zero date"), "{mode}: {sql}: {e}");
            let (_, e, _) = extended(&mut pg, &sql, &[], 0);
            let e = e.unwrap_or_default();
            assert!(e.starts_with("22008 MySQL zero date"), "{mode}: {sql}: {e}");
        }
        // a number or a condition holds no date
        assert_eq!(
            ok(&mut pg, "SELECT d + 0 FROM z WHERE id = 2"),
            ["0"],
            "{mode}"
        );
        assert_eq!(
            ok(&mut pg, "SELECT id FROM z WHERE d < '1960-01-01'"),
            ["2"],
            "{mode}"
        );
    }
}

#[test]
fn no_sql_mode_lets_one_out_of_a_range_frame() {
    let dir = unique_dir();
    let (_guard, _my, mut pg) = server(&dir);
    let sql = "SELECT count(*) OVER (ORDER BY d RANGE BETWEEN INTERVAL '1 day' PRECEDING \
               AND CURRENT ROW) FROM z";
    for mode in MODES {
        ok(&mut pg, mode);
        let e = q(&mut pg, sql).expect_err(sql);
        assert!(e.starts_with("22008 MySQL zero date"), "{mode}: {e}");
    }
}
