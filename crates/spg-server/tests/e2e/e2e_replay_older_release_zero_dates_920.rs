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

#[test]
fn an_older_release_log_replays_mysql_zero_dates_to_the_null_it_stored() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-mysql-zero-dates");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, rows) in [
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
            ("SELECT count(*) FROM spg_wal_quarantine", "0"),
        ] {
            assert_eq!(one(s, sql), rows, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
