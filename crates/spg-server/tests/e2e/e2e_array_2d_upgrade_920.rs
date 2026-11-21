//! 9.2.0 — the `int[][]`, `bigint[][]`, `text[][]` and `bool[][]` columns
//! 9.1.0 made still read and take writes. 9.2.0 makes a column spelled so
//! an ordinary array column, as PostgreSQL has one type for both; a 9.1.0
//! column keeps the two-dimensional type it was stored with. The fixture
//! is 9.1.0's own directory, checkpointed: `CREATE TABLE g (id int,
//! i int[][], b bigint[][], t text[][], o bool[][])` and two rows.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::path::Path;

#[test]
fn a_matrix_column_an_older_release_made_still_serves() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/array-2d/910-checkpoint");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws('|', id, i, b, t, o, i[2][1], array_dims(t), o[1][2]), ';' ORDER BY id) FROM g"
        ),
        "1|{{1,2},{3,NULL}}|{{10,20}}|{{a,b},{c,d}}|{{t,f},{f,t}}|3|[1:2][1:2]|f;2|{}|{{x}}|[1:1][1:1]"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'g'::regclass AND attnum > 1"
        ),
        "integer[],bigint[],text[],boolean[]"
    );
    ok(
        &mut s,
        "INSERT INTO g VALUES (3, '{{5}}', '{{7,8}}', '{{y,z}}', ARRAY[ARRAY[true], ARRAY[false]])",
    );
    ok(&mut s, "UPDATE g SET i = '{{9,9}}' WHERE id = 2");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws('|', id, i, b, t, o), ';' ORDER BY id) FROM g WHERE id > 1"
        ),
        "2|{{9,9}}|{{x}};3|{{5}}|{{7,8}}|{{y,z}}|{{t},{f}}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
