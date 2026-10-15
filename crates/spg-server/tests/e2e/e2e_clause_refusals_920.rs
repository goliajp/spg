//! 9.2.0 — an aggregate or a window function where it may not be, refused
//! as PostgreSQL 18.6 refuses it.
//!
//! An aggregate in WHERE ran as a plain call and was refused as a function
//! that does not exist, or with an empty table answered no rows; a window
//! function in WHERE reached the evaluator and raised an internal error.
//! Both are refused before any row is read, with PostgreSQL's code,
//! words and position, as are a windowed aggregate's ORDER BY and
//! DISTINCT, which pointed past the call.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_aggregate_or_window_function_out_of_place_is_refused_at_the_call() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ta (a int, b int)");
    for (sql, code, msg, pos) in [
        // the call in the clause, not an earlier one
        (
            "SELECT count(*) FROM ta WHERE sum(b) > 0",
            "42803",
            "aggregate functions are not allowed in WHERE",
            31,
        ),
        // the call in the clause, not an earlier one
        (
            "SELECT count(*) FROM ta HAVING rank() OVER () > 0",
            "42P20",
            "window functions are not allowed in HAVING",
            32,
        ),
        (
            "SELECT a FROM ta WHERE sum(b) > 1",
            "42803",
            "aggregate functions are not allowed in WHERE",
            24,
        ),
        (
            "UPDATE ta SET a = 2 WHERE max(b) > 0",
            "42803",
            "aggregate functions are not allowed in WHERE",
            27,
        ),
        (
            "DELETE FROM ta WHERE avg(b) > 0",
            "42803",
            "aggregate functions are not allowed in WHERE",
            22,
        ),
        (
            "SELECT a FROM ta x WHERE EXISTS (SELECT 1 FROM ta y WHERE sum(y.b) > 0)",
            "42803",
            "aggregate functions are not allowed in WHERE",
            59,
        ),
        (
            "SELECT a FROM ta WHERE count(*) OVER () > 0",
            "42P20",
            "window functions are not allowed in WHERE",
            24,
        ),
        (
            "SELECT a FROM ta WHERE rank() OVER (ORDER BY a) > 0",
            "42P20",
            "window functions are not allowed in WHERE",
            24,
        ),
        (
            "SELECT a FROM ta GROUP BY a HAVING row_number() OVER () > 0",
            "42P20",
            "window functions are not allowed in HAVING",
            36,
        ),
        (
            "SELECT sum(a ORDER BY b) OVER () FROM ta",
            "0A000",
            "aggregate ORDER BY is not implemented for window functions",
            8,
        ),
        (
            "SELECT 1, sum(a ORDER BY b) OVER () FROM ta",
            "0A000",
            "aggregate ORDER BY is not implemented for window functions",
            11,
        ),
        (
            "SELECT count(DISTINCT a) OVER () FROM ta",
            "0A000",
            "DISTINCT is not implemented for window functions",
            8,
        ),
        (
            "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a) OVER () FROM ta",
            "0A000",
            "OVER is not supported for ordered-set aggregate percentile_cont",
            8,
        ),
    ] {
        let (c, m, p) = refused(&mut s, sql);
        assert_eq!((c.as_str(), m.as_str()), (code, msg), "{sql}");
        assert_eq!(p, Some(pos.to_string()), "{sql}");
    }
    // a subquery's own aggregate is not the WHERE's
    ok(&mut s, "INSERT INTO ta VALUES (1, 2)");
    assert_eq!(
        ok(
            &mut s,
            "SELECT a FROM ta WHERE a > (SELECT sum(b) FROM ta) - 2"
        ),
        ["1"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
