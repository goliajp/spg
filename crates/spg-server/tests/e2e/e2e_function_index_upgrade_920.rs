//! 9.2.0 — an index over a user function that 9.1.0 made still serves.
//!
//! 9.2.0 stores the function an index expression calls bound to its schema
//! (`public.fp(n)`), and finds the index for `fp(n)` by that form; 9.1.0
//! stored the bare `fp(n)`. Its index has to keep answering a lookup and an
//! `ON CONFLICT (fp(n))` as written. The fixture is 9.1.0's own directory,
//! checkpointed: `CREATE FUNCTION fp(x int) … 'SELECT x % 10'`, `CREATE
//! TABLE j (n int)`, `CREATE UNIQUE INDEX j_fp ON j (fp(n))`.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{err, one};
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::path::Path;

#[test]
fn a_function_index_an_older_release_made_still_serves() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/function-index/910-checkpoint");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, "INSERT INTO j VALUES (1), (2)");
    ok(
        &mut s,
        "INSERT INTO j VALUES (11) ON CONFLICT (fp(n)) DO NOTHING",
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(n::text, ',' ORDER BY n) FROM j"),
        "1,2"
    );
    assert_eq!(
        one(&mut s, "EXPLAIN SELECT n FROM j WHERE fp(n) = 2"),
        "Index Scan using j_fp on j  (cost=0.15..8.16 rows=1 width=4),  Index Cond: (fp(n) = 2)"
    );
    let e = err(&mut s, "INSERT INTO j VALUES (12)");
    assert!(
        e.contains("duplicate key value violates unique constraint \"j_fp\""),
        "{e}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
