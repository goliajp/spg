//! MySQL CREATE TABLE … SELECT over a derived table and a view over its `*`,
//! logged by 9.1.0, replay to what 9.1.0 made. The fixture is the log the
//! published 9.1.0 server left, in a MySQL session, when killed after:
//!
//! ```text
//!   CREATE TABLE m (id int, tt tinytext, nu int unsigned, v varchar(9))
//!   INSERT INTO m VALUES (1, 'abc', 5, 'abc')
//!   CREATE TABLE c AS SELECT * FROM (SELECT id, tt, nu, regexp_substr(v,'b') a FROM m) d
//!   INSERT INTO c VALUES (2, repeat('x',300), -7, 'abcdefghijkl')
//!   CREATE VIEW w AS SELECT * FROM (SELECT id, v FROM m) d
//!   CREATE TABLE c2 AS SELECT tt, nu, a FROM (SELECT tt, nu, concat(v,'x') a FROM m) d
//!   INSERT INTO c2 VALUES (repeat('y',300), -8, 'abcdefghijklmnop')
//!   CREATE TABLE c3 AS SELECT *, concat(v,'z') k FROM (SELECT v, id FROM m) d
//!   INSERT INTO c3 VALUES ('abcdefghi', 3, 'abcdefghijklmnop')
//!   CREATE TABLE c4 AS SELECT tt, concat(v,'x') w, 'q' s FROM m
//!   INSERT INTO c4 VALUES (repeat('y',300), 'abcdefghijklmnop', 'qrs')
//!   CREATE TABLE n (nu int unsigned)
//!   INSERT INTO n VALUES (5), (6), (6)
//!   CREATE TABLE a AS SELECT avg(nu) x FROM n
//!   INSERT INTO a VALUES (1.5)
//!   DELETE FROM a WHERE x = 5.6667
//!   CREATE TABLE a2 AS SELECT avg(nu) x FROM n
//!   CREATE TABLE b AS SELECT cast(v AS binary) x FROM m
//!   INSERT INTO b VALUES ('xyz')
//! ```
//!
//! 9.1.0 gave each table the types of the rows it was made from, and the
//! row it committed to each fits no narrower column. It stored an AVG at its
//! scale, 5.6667, so its DELETE found that row, and a cast to BINARY as text.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_older_release_log_replays_mysql_tables_made_from_derived_tables() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-mysql-derived-star");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        for (table, columns) in [
            ("c", "id:integer,tt:text,nu:bigint,a:text"),
            ("c2", "tt:text,nu:bigint,a:text"),
            ("c3", "v:character varying,id:integer,k:text"),
            ("c4", "tt:text,w:text,s:text"),
            ("b", "x:text"),
        ] {
            let sql = format!(
                "SELECT string_agg(column_name || ':' || data_type, ',' ORDER BY ordinal_position) \
                 FROM information_schema.columns WHERE table_name = '{table}'"
            );
            assert_eq!(one(s, &sql), columns, "{table}");
        }
        for (sql, rows) in [
            (
                "SELECT string_agg(concat_ws(':', id, length(tt), nu, a), ',' ORDER BY id) FROM c",
                "1:3:5:b,2:300:-7:abcdefghijkl",
            ),
            (
                "SELECT string_agg(concat_ws(':', length(tt), nu, a), ',' ORDER BY nu DESC) FROM c2",
                "3:5:abcx,300:-8:abcdefghijklmnop",
            ),
            (
                "SELECT string_agg(concat_ws(':', v, id, k), ',' ORDER BY id) FROM c3",
                "abc:1:abcz,abcdefghi:3:abcdefghijklmnop",
            ),
            (
                "SELECT string_agg(concat_ws(':', length(tt), w, s), ',' ORDER BY length(tt)) FROM c4",
                "3:abcx:q,300:abcdefghijklmnop:qrs",
            ),
            ("SELECT string_agg(id || ':' || v, ',') FROM w", "1:abc"),
            ("SELECT string_agg(x::text, ',') FROM a", "1.5"),
            ("SELECT x = 5.6667 FROM a2", "t"),
            ("SELECT string_agg(x, ',' ORDER BY x) FROM b", "abc,xyz"),
            ("SELECT count(*) FROM spg_wal_quarantine", "0"),
        ] {
            assert_eq!(one(s, sql), rows, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
