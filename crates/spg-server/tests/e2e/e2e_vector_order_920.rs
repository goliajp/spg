//! 9.2.0 — pgvector's ordering of vectors: element by element, then the
//! shorter first, `-0` equal to `0`, as PostgreSQL 18.6 with pgvector
//! 0.8.7 orders them. SPG refused `ORDER BY v` and `DISTINCT` outright, had
//! no `<`, `<=`, `>`, `>=` and no `vector_cmp`, sorted GROUP BY and window
//! keys by their text (`[1,2,3]` before `[1,2]`), counted `[-0,2]` and
//! `[0,2]` as two values, and answered `max(v)`, which PostgreSQL refuses.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const ROWS: &str = "insert into vo values (1, '[1,2,3]', '[1,2,3]'), (2, '[1,2]', '[1,2]'), \
     (3, '[0,9]', '[0,9]'), (4, '[1,2,3,0]', '[1,2,3,0]'), (5, '[-1]', '[-1]'), \
     (6, null, null), (7, '[1,2]', '[1,2]')";

#[test]
fn vectors_order_as_pgvector_orders_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    ok(&mut s, "create table vo (id int, v vector, h halfvec)");
    ok(&mut s, ROWS);
    for (sql, want) in [
        (
            "select id from vo order by v, id",
            vec!["5", "3", "2", "7", "1", "4", "6"],
        ),
        (
            "select id from vo order by h desc, id",
            vec!["6", "4", "1", "2", "7", "3", "5"],
        ),
        (
            "select distinct v from vo order by v",
            vec!["[-1]", "[0,9]", "[1,2]", "[1,2,3]", "[1,2,3,0]", "NULL"],
        ),
        (
            "select v, count(*) from vo group by v order by v",
            vec![
                "[-1]|1",
                "[0,9]|1",
                "[1,2]|2",
                "[1,2,3]|1",
                "[1,2,3,0]|1",
                "NULL|1",
            ],
        ),
        (
            "select id, row_number() over (order by v, id) from vo order by id",
            vec!["1|5", "2|3", "3|2", "4|6", "5|1", "6|7", "7|4"],
        ),
        (
            "select array_agg(id order by v desc nulls last, id) from vo",
            vec!["{4,1,2,7,3,5,6}"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err_detail(&mut s, "select max(v) from vo").0,
        "42883 function max(vector) does not exist"
    );
}

#[test]
fn vectors_compare_as_pgvector_compares_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    ok(&mut s, "create table vo (id int, v vector, h halfvec)");
    ok(&mut s, ROWS);
    ok(
        &mut s,
        "insert into vo values (8, '[-0,2]', '[-0,2]'), (9, '[0,2]', '[0,2]')",
    );
    for (sql, want) in [
        (
            "select '[1,2]'::vector < '[1,2,3]'::vector, '[1,3]'::vector > '[1,2,3]'::vector, \
             '[1,2]'::vector = '[1,2]'::vector, '[1,2]'::vector <> '[1,2,0]'::vector, \
             '[1,2]'::vector <= '[1,2]'::vector, '[0,0]'::vector >= '[-0,0]'::vector",
            vec!["t|t|t|t|t|t"],
        ),
        // an untyped literal is read as a vector of any dimension
        (
            "select id from vo where v > '[1,2]' order by id",
            vec!["1", "4"],
        ),
        (
            "select id from vo where h <= '[0,9]' order by id",
            vec!["3", "5", "8", "9"],
        ),
        (
            "select id from vo where v in ('[1,2]', '[0,2]') order by id",
            vec!["2", "7", "8", "9"],
        ),
        (
            "select vector_cmp('[1,2]', '[1,3]'), halfvec_cmp('[1,2]', '[1,2,0]'), \
             vector_cmp('[0]', '[-0]'), vector_cmp(null, '[1]')",
            vec!["-1|-1|0|NULL"],
        ),
        (
            "select count(distinct v), count(distinct h) from vo",
            vec!["6|6"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a literal that is no vector is the vector's input error
    for (sql, want) in [
        ("select '[1,2]'::vector >= 'nope'", "vector: \"nope\""),
        ("select id from vo where v >= 'nope'", "vector: \"nope\""),
        ("select id from vo where 'x' < h", "halfvec: \"x\""),
        ("select v < 'abc' from vo", "vector: \"abc\""),
    ] {
        let want = format!("22P02 invalid input syntax for type {want}");
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}
