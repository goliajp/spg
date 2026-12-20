//! 9.2.0 — the read-only entry points of a MySQL session read a zero date
//! as `execute` does: its text is a date where `sql_mode` has no
//! `NO_ZERO_DATE`, and is refused where it has.

use spg_engine::{CancelToken, Engine, QueryResult, StreamItem};

use super::e2e_mysql_zero_dates_920::{my, run};

const BY_TEXT: &str = "SELECT id FROM z WHERE d = '0000-00-00'";
const BY_DATETIME: &str = "SELECT id FROM z WHERE dt = '0000-00-00 00:00:00'";
const CAST: &str = "SELECT id FROM z WHERE d = CAST('0000-00-00' AS DATE) AND date(dt) = d";

/// How many rows each read-only path gives for `sql`.
fn counts(e: &Engine, sql: &str) -> [Result<usize, String>; 3] {
    let cancel = CancelToken::none();
    let whole = e.execute_readonly(sql).map(|r| match r {
        QueryResult::Rows { rows, .. } => rows.len(),
        _ => panic!("{sql}: no rows"),
    });
    let prepared = e
        .prepare_select_streaming(sql)
        .and_then(|p| e.execute_readonly_select_prepared(&p.stmt, cancel))
        .map(|r| match r {
            QueryResult::Rows { rows, .. } => rows.len(),
            _ => panic!("{sql}: no rows"),
        });
    let mut n = 0;
    let streamed = e
        .execute_readonly_select_streaming(sql, cancel, |item| {
            n += usize::from(matches!(item, StreamItem::Row(..)));
            Ok(())
        })
        .map(|_| n);
    [whole, prepared, streamed].map(|r| r.map_err(|e| e.to_string()))
}

#[test]
fn a_read_only_path_reads_it_under_the_session_s_mode() {
    let mut e = my();
    for sql in [BY_TEXT, BY_DATETIME, CAST] {
        assert_eq!(counts(&e, sql), [Ok(1), Ok(1), Ok(1)], "{sql}");
    }
    run(&mut e, "SET sql_mode = DEFAULT");
    for got in counts(&e, BY_TEXT) {
        let got = got.expect_err("refused under NO_ZERO_DATE");
        assert!(got.contains("Incorrect DATE value: '0000-00-00'"), "{got}");
    }
    assert!(e.mysql_warnings().is_empty(), "a read publishes none");
}
