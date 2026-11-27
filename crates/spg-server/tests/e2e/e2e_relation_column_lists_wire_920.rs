//! 9.2.0 — a relation with a column list, and a simple derived table, read
//! over the wire through the stored table's index, as PostgreSQL 18.6
//! pulls the derived table up. An autocommit SELECT takes the streaming
//! path, which read the derived table whole: a key lookup in 200 000 rows
//! scanned them all. A column the query does not read is still checked.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_renamed_or_derived_table_is_read_through_its_index_over_the_wire() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table ix (x int primary key, y int)");
    ok(
        &mut s,
        "insert into ix select g, g from generate_series(1, 2000) g",
    );
    ok(&mut s, "analyze ix");
    let scans = |s: &mut std::net::TcpStream| -> u64 {
        one(
            s,
            "select idx_scan from pg_stat_user_tables where relname = 'ix'",
        )
        .parse()
        .unwrap()
    };
    for sql in [
        "select t.q from ix t(p, q) where p = 3",
        "select q from ix t(p, q) where p = 3",
        "select y from (select * from ix) t where x = 3",
    ] {
        let before = scans(&mut s);
        assert_eq!(one(&mut s, sql), "3", "{sql}");
        assert_eq!(scans(&mut s), before + 1, "{sql}");
    }
    for sql in [
        "select count(*) from (select x, nosuch from ix) s",
        "select count(*) from ix t(p, q) where t.x = 3",
    ] {
        assert!(err(&mut s, sql).contains("does not exist"), "{sql}");
    }
}
