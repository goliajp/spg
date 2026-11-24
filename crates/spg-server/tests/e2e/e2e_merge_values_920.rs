//! 9.2.0 — a value a MERGE writes keeps what its type says: an INSERT
//! action wrote a timestamptz as the wall clock it read in the session's
//! zone, and one into a partitioned table took the source rows as they
//! were read at the statement's start. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn merge_keeps_each_value_s_type() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let cases = [
        ("set timezone = 'Asia/Tokyo'", ""),
        (
            "create table p (k int, t timestamptz, n numeric(6,2), j jsonb, a int[], b bytea, x text, u uuid) partition by list (k)",
            "",
        ),
        ("create table p1 partition of p for values in (1)", ""),
        (
            "create table src (k int, t timestamptz, n numeric(6,2), j jsonb, a int[], b bytea, x text, u uuid)",
            "",
        ),
        (
            "insert into src values (1, '2024-01-02 03:04:05+00', 12.5, '{\"a\": [1, 2]}', '{1,NULL,3}', '\\x00ff', null, 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'), (1, null, null, 'null', '{}', '', 'it''s', null)",
            "",
        ),
        (
            "merge into p using src s on p.k = s.k and false when not matched then insert values (s.k, s.t, s.n, s.j, s.a, s.b, s.x, s.u) returning p.*",
            "1|2024-01-02 12:04:05+09|12.50|{\"a\": [1, 2]}|{1,NULL,3}|\\x00ff||a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11\n1|||null|{}|\\x|it's|",
        ),
        (
            "select * from p order by t nulls last",
            "1|2024-01-02 12:04:05+09|12.50|{\"a\": [1, 2]}|{1,NULL,3}|\\x00ff||a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11\n1|||null|{}|\\x|it's|",
        ),
    ];
    for (sql, want) in cases {
        // the helper spells NULL out; psql prints nothing
        let rows = ok(&mut s, sql).join("\n");
        let cells = rows.split('\n').map(|r| {
            r.split('|')
                .map(|c| if c == "NULL" { "" } else { c })
                .collect::<Vec<_>>()
                .join("|")
        });
        assert_eq!(cells.collect::<Vec<_>>().join("\n"), want, "{sql}");
    }
}

#[test]
fn merge_inserts_an_instant() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let cases = [
        ("set timezone = 'Asia/Tokyo'", ""),
        ("create table pp (k int, t timestamptz)", ""),
        ("create table src (k int, t timestamptz)", ""),
        ("insert into src values (1, '2024-01-02 03:04:05+00')", ""),
        (
            "merge into pp using src s on pp.k = s.k when not matched then insert values (s.k, s.t)",
            "",
        ),
        (
            "with c as (select * from src) select t from c",
            "2024-01-02 12:04:05+09",
        ),
        (
            "with c as (select * from src) insert into pp select * from c",
            "",
        ),
        (
            "select * from pp",
            "1|2024-01-02 12:04:05+09\n1|2024-01-02 12:04:05+09",
        ),
        ("insert into src values (2, '2024-06-01 00:00:00+00')", ""),
        ("insert into pp values (2, null)", ""),
        (
            "merge into pp using src s on pp.k = s.k when matched then update set t = s.t when not matched then insert values (s.k, s.t) returning pp.*",
            "1|2024-01-02 12:04:05+09\n1|2024-01-02 12:04:05+09\n2|2024-06-01 09:00:00+09",
        ),
        (
            "merge into pp using (select 3 as k, timestamptz '2024-01-01 00:00+05' as t) s on pp.k = s.k when not matched then insert values (s.k, s.t)",
            "",
        ),
        (
            "select * from pp order by k, t",
            "1|2024-01-02 12:04:05+09\n1|2024-01-02 12:04:05+09\n2|2024-06-01 09:00:00+09\n3|2024-01-01 04:00:00+09",
        ),
    ];
    for (sql, want) in cases {
        // the helper spells NULL out; psql prints nothing
        let rows = ok(&mut s, sql).join("\n");
        let cells = rows.split('\n').map(|r| {
            r.split('|')
                .map(|c| if c == "NULL" { "" } else { c })
                .collect::<Vec<_>>()
                .join("|")
        });
        assert_eq!(cells.collect::<Vec<_>>().join("\n"), want, "{sql}");
    }
}
