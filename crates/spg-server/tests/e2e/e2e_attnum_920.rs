//! 9.2.0 — a column keeps its number when another is dropped.
//!
//! Every surface numbered columns by position, so dropping one moved the
//! number of each column after it: an index, a constraint, a default, a
//! comment and `information_schema` all pointed at the next column over
//! for any client that had read them before, and `pg_attribute` had no
//! row for the dropped one. Expected values are PostgreSQL 18.6's for the
//! same statements; they are read again after a kill, and after a
//! checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn every_surface_keeps_a_columns_number_through_a_drop() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int NOT NULL DEFAULT 7, c text, d int)",
        "CREATE INDEX t_bc ON t (b, c)",
        "ALTER TABLE t ADD CONSTRAINT t_d_pos CHECK (d > 0)",
        "ALTER TABLE t ADD CONSTRAINT t_bu UNIQUE (b, d)",
        "COMMENT ON COLUMN t.c IS 'c-c'",
        "INSERT INTO t SELECT g, g, 'x', g FROM generate_series(1, 20) g",
        "ANALYZE t",
        "ALTER TABLE t DROP COLUMN a",
        "ALTER TABLE t ADD COLUMN e int DEFAULT 5",
        // a later rewrite of another column keeps the numbers
        "ALTER TABLE t ALTER COLUMN d TYPE bigint",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        let q = |s: &mut std::net::TcpStream, sql: &str| one(s, sql);
        assert_eq!(
            q(
                s,
                "SELECT string_agg(attname || '=' || attnum || ':' || attisdropped, ',' ORDER BY attnum) \
                 FROM pg_attribute WHERE attrelid = 't'::regclass AND attnum > 0"
            ),
            "........pg.dropped.1........=1:true,b=2:false,c=3:false,d=4:false,e=5:false"
        );
        assert_eq!(
            q(s, "SELECT relnatts FROM pg_class WHERE oid = 't'::regclass"),
            "5"
        );
        assert_eq!(
            q(
                s,
                "SELECT indkey::text FROM pg_index WHERE indexrelid = 't_bc'::regclass"
            ),
            "2 3"
        );
        assert_eq!(
            q(
                s,
                "SELECT string_agg(conname || '=' || conkey::text, ',' ORDER BY conname) \
                 FROM pg_constraint WHERE conrelid = 't'::regclass"
            ),
            "t_b_not_null={2},t_bu={2,4},t_d_pos={4}"
        );
        assert_eq!(
            q(
                s,
                "SELECT string_agg(adnum::text, ',' ORDER BY adnum) FROM pg_attrdef \
                 WHERE adrelid = 't'::regclass"
            ),
            "2,5"
        );
        assert_eq!(
            q(
                s,
                "SELECT string_agg(column_name || '=' || ordinal_position, ',' ORDER BY ordinal_position) \
                 FROM information_schema.columns WHERE table_name = 't'"
            ),
            "b=2,c=3,d=4,e=5"
        );
        assert_eq!(
            q(
                s,
                "SELECT coalesce(col_description('t'::regclass, 3), '-') || '|' \
                 || coalesce(col_description('t'::regclass, 2), '-')"
            ),
            "c-c|-"
        );
        assert_eq!(q(s, "SELECT * FROM t LIMIT 1"), "1|x|1|5");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn keys_parents_and_children_number_their_own_columns() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tt (a int, b text NOT NULL DEFAULT 'x', c int, d varchar(10) COLLATE \"C\")",
        "ALTER TABLE tt DROP COLUMN b",
        "ALTER TABLE tt DROP COLUMN d",
        "ALTER TABLE tt ADD COLUMN e serial",
        "CREATE TABLE p (x int, id int PRIMARY KEY, y int)",
        "ALTER TABLE p DROP COLUMN x",
        "CREATE TABLE ch (z int, pid int REFERENCES p (id), w int)",
        "ALTER TABLE ch DROP COLUMN z",
        "ALTER TABLE ch ADD CONSTRAINT wpos CHECK (w > 0 AND pid > 0)",
        "CREATE TABLE q (junk int, a int, k int) PARTITION BY RANGE (k)",
        "ALTER TABLE q DROP COLUMN junk",
        "CREATE TABLE q1 PARTITION OF q FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE ip (a int, b int, c int)",
        "CREATE TABLE ic (d int) INHERITS (ip)",
        "ALTER TABLE ip DROP COLUMN b",
        "CREATE INDEX ic_cd ON ic (c, d)",
    ] {
        ok(&mut s, sql);
    }
    let atts = "SELECT string_agg(attrelid::regclass::text || ':' || attname || '=' || attnum, ',' \
                ORDER BY attrelid::regclass::text, attnum) FROM pg_attribute \
                WHERE attrelid IN ('tt'::regclass, 'q'::regclass, 'q1'::regclass, 'ip'::regclass, \
                'ic'::regclass) AND attnum > 0";
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, atts),
            "ic:a=1,ic:........pg.dropped.2........=2,ic:c=3,ic:d=4,\
             ip:a=1,ip:........pg.dropped.2........=2,ip:c=3,\
             q:........pg.dropped.1........=1,q:a=2,q:k=3,q1:a=1,q1:k=2,\
             tt:a=1,tt:........pg.dropped.2........=2,tt:c=3,tt:........pg.dropped.4........=4,tt:e=5"
        );
        // the placeholder keeps the dropped type's modifier and collation
        assert_eq!(
            one(
                s,
                "SELECT atttypid || '|' || attlen || '|' || atttypmod || '|' || attcollation \
                 || '|' || attnotnull || '|' || atthasdef || '|' || (attstattarget IS NULL) \
                 FROM pg_attribute WHERE attrelid = 'tt'::regclass AND attnum = 4"
            ),
            "0|-1|14|950|false|false|true"
        );
        // PG 18 leaves attstattarget unset on a live column too
        assert_eq!(
            one(
                s,
                "SELECT attstattarget IS NULL FROM pg_attribute \
                 WHERE attrelid = 'tt'::regclass AND attnum = 1"
            ),
            "t"
        );
        assert_eq!(
            one(
                s,
                "SELECT refobjsubid FROM pg_depend WHERE refobjid = 'tt'::regclass \
                 AND classid = 'pg_class'::regclass AND deptype IN ('a', 'i')"
            ),
            "5"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(conname || '=' || coalesce(conkey::text, '-') || '/' \
                 || coalesce(confkey::text, '-'), ' ' ORDER BY conname COLLATE \"C\") \
                 FROM pg_constraint WHERE conrelid IN ('p'::regclass, 'ch'::regclass)"
            ),
            "ch_pid_fkey={2}/{2} p_id_not_null={2}/- p_pkey={2}/- wpos={3,2}/-"
        );
        assert_eq!(
            one(
                s,
                "SELECT partattrs::text FROM pg_partitioned_table WHERE partrelid = 'q'::regclass"
            ),
            "3"
        );
        assert_eq!(
            one(
                s,
                "SELECT indkey::text FROM pg_index WHERE indexrelid = 'ic_cd'::regclass"
            ),
            "3 4"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn statistics_and_element_types_keep_the_numbers() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int NOT NULL DEFAULT 7, c text, d int, f int[])",
        "INSERT INTO t SELECT g, g, 'x', g, ARRAY[g] FROM generate_series(1, 20) g",
        "ANALYZE t",
        "ALTER TABLE t DROP COLUMN a",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(staattnum::text, ',' ORDER BY staattnum) FROM pg_statistic \
                 WHERE starelid = 't'::regclass"
            ),
            "2,3,4,5"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(collection_type_identifier, ',') \
                 FROM information_schema.element_types WHERE object_name = 't'"
            ),
            "5"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
