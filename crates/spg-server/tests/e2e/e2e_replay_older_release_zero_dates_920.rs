//! What 9.1.0 made of MySQL's `0000-00-00` in a session without
//! `NO_ZERO_DATE` is what its log replays to: it had no such value and
//! stored NULL, where this release stores the zero date. The fixture is the
//! log the published 9.1.0 server left, with `SPG_WAL_ROW_REDO=0`, when
//! killed after these statements, the ones it refused left out:
//!
//! ```text
//!   SET sql_mode = ''
//!   CREATE TABLE z (id INT PRIMARY KEY, d DATE, dt DATETIME, n INT, s VARCHAR(40))
//!   INSERT INTO z SELECT 1, CAST('0000-00-00' AS DATE), NULL, 0, 'cast'
//!   INSERT INTO z SELECT 2, NULL, CAST('0000-00-00 00:00:00' AS DATETIME), 0, 'castdt'
//!   INSERT INTO z SELECT 3, STR_TO_DATE('0000-00-00', '%Y-%m-%d'), NULL, 0, 'std'
//!   INSERT INTO z SELECT 4, NULL, NULL, UNIX_TIMESTAMP('0000-00-00'), 'unix'
//!   INSERT INTO z SELECT 7, '2020-01-02', '2020-01-02 03:04:05', 0, 'day'
//!   INSERT INTO z SELECT 12, NULL, NULL, 0, JSON_ARRAY(dt) FROM z WHERE id = 7
//!   CREATE TABLE k (id INT, d DATE NOT NULL)
//!   INSERT INTO k VALUES (1, '2020-01-02')
//!   UPDATE k SET id = 9 WHERE d IS NULL
//!   DELETE FROM k WHERE d IS NULL
//!   UPDATE z SET n = 5 WHERE dt = '2020-01-02 03:04:05'
//! ```
//!
//! 9.1.0 read the same rows before it was killed and from a copy of its log.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::unique_dir;

/// Check `cases` on a copy of the log in `fixture`, as replayed and after
/// each restart.
fn replayed(fixture: &str, cases: &[(&str, &str)]) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution")
        .join(fixture);
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, rows) in cases {
            assert_eq!(one(s, sql), *rows, "{sql}");
        }
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_older_release_log_replays_mysql_zero_dates_to_the_null_it_stored() {
    replayed(
        "910-wal-mysql-zero-dates",
        &[
            (
                "SELECT string_agg(concat_ws('|', id, coalesce(d::text, '-'), \
                 coalesce(dt::text, '-'), coalesce(n::text, '-')), ',' ORDER BY id) FROM z \
                 WHERE id < 12",
                "1|-|-|0,2|-|-|0,3|-|-|0,4|-|-|-,7|2020-01-02|2020-01-02 03:04:05|5",
            ),
            (
                "SELECT d::text || '|' || s FROM z WHERE id = 7",
                "2020-01-02|day",
            ),
            (
                "SELECT string_agg(id || '|' || d, ',') FROM k",
                "1|2020-01-02",
            ),
        ],
    );
}

/// 9.1.0 took `TRADITIONAL` and `ANSI` for no mode, told them as written
/// and read `"dq"` as a string under either.
/// It refused the number 0 and every `0000-00-00` written to a date column,
/// under INSERT IGNORE as well, so no log of it holds such a write. The
/// fixture is its log after these statements, the refused ones among them
/// left out:
///
/// ```text
///   SET sql_mode = ''
///   CREATE TABLE z (id INT PRIMARY KEY, d DATE, dt DATETIME, s VARCHAR(40))
///   CREATE TABLE k (id INT PRIMARY KEY, d DATE NOT NULL, dt DATETIME NOT NULL)
///   INSERT INTO z VALUES (8, '2020-01-02', '2020-01-02 03:04:05', 'day')
///   INSERT INTO k VALUES (5, '2020-01-02', '2020-01-02 03:04:05')
///   INSERT INTO z SELECT 11, d, dt, 'col' FROM k WHERE id = 5
///   CREATE TABLE a AS SELECT id, d, 0 + 0 AS n FROM z WHERE id = 11
///   SET sql_mode = 'TRADITIONAL'
///   INSERT INTO z VALUES (13, NULL, NULL, 'a')
///   INSERT INTO z SELECT 14, d, dt, 'trad2' FROM k WHERE id = 5
///   INSERT INTO z SELECT 16, NULL, NULL, @@sql_mode
///   DO $$ BEGIN INSERT INTO z SELECT 17, NULL, NULL, current_setting('sql_mode'); END $$
///   SET sql_mode = 'ANSI'
///   INSERT INTO z VALUES (15, NULL, NULL, "dq")
///   INSERT INTO z SELECT 18, NULL, NULL, @@sql_mode
/// ```
#[test]
fn an_older_release_log_replays_under_the_modes_it_knew() {
    replayed(
        "910-wal-mysql-combined-modes",
        &[
            (
                "SELECT string_agg(concat_ws('|', id, coalesce(d::text, '-'), \
                 coalesce(dt::text, '-'), s), ',' ORDER BY id) FROM z",
                "8|2020-01-02|2020-01-02 03:04:05|day,11|2020-01-02|2020-01-02 03:04:05|col,\
                 13|-|-|a,14|2020-01-02|2020-01-02 03:04:05|trad2,15|-|-|dq,\
                 16|-|-|TRADITIONAL,17|-|-|TRADITIONAL,18|-|-|ANSI",
            ),
            (
                "SELECT string_agg(concat_ws('|', id, d, dt), ',') FROM k",
                "5|2020-01-02|2020-01-02 03:04:05",
            ),
            (
                "SELECT string_agg(concat_ws('|', id, d, n), ',') FROM a",
                "11|2020-01-02|0",
            ),
        ],
    );
}
