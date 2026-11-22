//! 9.2.0 — `q.*` in an expression names the FROM item `q`, so with no such
//! item PostgreSQL 18.6 answers 42P01 `missing FROM-clause entry for table
//! "q"`, in a WHERE, an ORDER BY, a GROUP BY, a call's argument and a row
//! constructor. SPG read `q.*` as a column named `q` and answered 42703
//! `column "q" does not exist`. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_whole_row_of_no_from_item_is_a_missing_entry() {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE z (a int, b text)");
    run(&mut e, "INSERT INTO z VALUES (1, 'x')");
    let missing = "ERROR:  42P01: missing FROM-clause entry for table \"q\"";
    for sql in [
        "SELECT 1 FROM z WHERE (q.*) IS NULL",
        "SELECT a FROM z ORDER BY q.*",
        "SELECT q.* IS NULL FROM z",
        "SELECT count(q.*) FROM z",
        "SELECT row_to_json(q.*) FROM z",
        "SELECT a FROM z GROUP BY q.*",
        "SELECT row(q.*, 1) FROM z",
    ] {
        assert_eq!(run(&mut e, sql), missing, "{sql}");
    }
    // the FROM item's own whole row still reads
    assert_eq!(
        run(&mut e, "SELECT (z.*) IS NULL, z.* IS NOT NULL FROM z"),
        "f|t"
    );
    assert_eq!(run(&mut e, "SELECT row(z.*, 1) IS NOT NULL FROM z"), "t");
}
