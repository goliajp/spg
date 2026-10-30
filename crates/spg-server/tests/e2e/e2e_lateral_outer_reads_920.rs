//! 9.2.0 — a LATERAL subquery with a FROM of its own reads the row to its
//! left by a bare name, in a nested subquery or WITH query, as a whole row
//! and as `l.*`, as on PostgreSQL 18.6. SPG spliced the left row in only
//! by a qualified name, or a bare one where the body had no FROM, and
//! failed with `column "k" does not exist`, `missing FROM-clause entry`
//! or `subquery reached row eval`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_lateral_subquery_reads_the_left_row_by_any_spelling() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table l(k int, s text)");
    ok(&mut s, "insert into l values (1,'a'),(2,'b'),(3,'c')");
    ok(&mut s, "create table big(v int)");
    ok(&mut s, "insert into big values (1),(2),(3),(4)");
    let same = vec!["1|1", "2|2", "3|3"];
    let tens = vec!["1|10", "2|20", "3|30"];
    for (sql, want) in [
        (
            "select k, x.* from l, lateral (select v from big where v = k) x order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select count(*) c from big where v <= k) x \
             order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l join lateral (select v from big where v = k + 1) x on true \
             order by 1, 2",
            vec!["1|2", "2|3", "3|4"],
        ),
        (
            "select k, x.* from l, lateral (select v from big where v = (select k)) x \
             order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select v from big \
             where exists (select 1 where v = l.k)) x order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select (select k * 10) z) x order by 1, 2",
            tens.clone(),
        ),
        (
            "select k, x.* from l, lateral (with w as (select (select l.k * 10) z) \
             select z from w) x order by 1, 2",
            tens,
        ),
        (
            "select k, x.* from l, lateral (with w as (select v from big) \
             select count(*) c from w where v <= k) x order by 1, 2",
            same,
        ),
        (
            "select x.* from l, lateral (select l, v from big where v = 1) x order by 1",
            vec!["(1,a)|1", "(2,b)|1", "(3,c)|1"],
        ),
        (
            "select x.* from l, lateral (select l.*, 1 z) x order by 1",
            vec!["1|a|1", "2|b|1", "3|c|1"],
        ),
        (
            "select x.* from l, lateral (select l.*, v from big where v = 1) x order by 1",
            vec!["1|a|1", "2|b|1", "3|c|1"],
        ),
        (
            "select x.k, x.s, x.v from l, lateral (select l.*, v from big where v = k) x \
             order by 1",
            vec!["1|a|1", "2|b|2", "3|c|3"],
        ),
        (
            "select x.* from l, lateral (with w as (select l.*) select * from w) x order by 1",
            vec!["1|a", "2|b", "3|c"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    let (code, msg, position) = refused(
        &mut s,
        "select k, x.* from l, lateral (select l.*) x order by 1",
    );
    assert_eq!(code, "42702");
    assert_eq!(msg, "column reference \"k\" is ambiguous");
    assert_eq!(position.as_deref(), Some("8"));
}
