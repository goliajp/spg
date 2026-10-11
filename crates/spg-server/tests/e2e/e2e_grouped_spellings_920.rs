//! 9.2.0 — over one table, `lj.val` and `val` are one column to GROUP BY.
//! `SELECT lj.val, count(*) FROM lj GROUP BY val` and the other way round
//! said the column must appear in the GROUP BY clause, as did `x.val`
//! beside `GROUP BY val` and `upper(lj.name)` beside `GROUP BY
//! upper(name)`. A column that is not there is still refused under the
//! name it was written with. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_grouping_key_matches_however_it_is_qualified() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    ok(
        &mut s,
        "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 3, 'c')",
    );
    ok(&mut s, "CREATE TABLE lk (id int, vals int)");
    ok(
        &mut s,
        "INSERT INTO lk VALUES (1, 2), (2, 3), (3, 3), (3, 4)",
    );
    for (sql, want) in [
        (
            "SELECT lj.val, count(*) FROM lj GROUP BY val ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT val, count(*) FROM lj GROUP BY lj.val ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT x.val, count(*) FROM lj x GROUP BY val ORDER BY x.val",
            "2|1,3|2",
        ),
        (
            "SELECT val, count(*) FROM lj x GROUP BY x.val HAVING count(x.id) > 1",
            "3|2",
        ),
        (
            "SELECT upper(lj.name), count(*) FROM lj GROUP BY upper(name) ORDER BY 1",
            "A|1,B|1,C|1",
        ),
        (
            "SELECT public.lj.val, count(*) FROM lj GROUP BY val ORDER BY 1",
            "2|1,3|2",
        ),
        // over a join a qualifier is what tells two `id`s apart
        (
            "SELECT lj.id, count(*) FROM lj JOIN lk ON lk.id = lj.id GROUP BY lj.id ORDER BY 1",
            "1|1,2|1,3|2",
        ),
        (
            "SELECT lk.id, count(*) FROM lj JOIN lk ON lk.vals = lj.val GROUP BY lk.id ORDER BY 1",
            "1|1,2|2,3|2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT lj.nosuch FROM lj GROUP BY val",
            "42703 column lj.nosuch does not exist",
        ),
        (
            "SELECT val FROM lj GROUP BY lj.nosuch",
            "42703 column lj.nosuch does not exist",
        ),
        (
            "SELECT name, count(*) FROM lj GROUP BY lj.val",
            "42803 column \"lj.name\" must appear in the GROUP BY clause or be used in an \
             aggregate function",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
