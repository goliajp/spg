//! Two-dimensional `int[][]`, `text[][]` and `bigint[][]` columns: a text
//! literal is read as a matrix, NULL elements and the empty array are
//! kept, subscripts and `array_dims` see both dimensions, the values
//! survive a snapshot, and a ragged literal is refused. `int[][]` is the
//! same type as `int[]`. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const ROWS: &str =
    "SELECT id, i, s, b, i[2][3], s[2][2], b[1][1], array_dims(i), i::text FROM t ORDER BY id";
const WANT: &str = "1|{{1,2,3},{4,5,6}}|{{a,b},{c,d}}|{{9999999999,8888888888}}|6|d|9999999999|[1:2][1:3]|{{1,2,3},{4,5,6}}
2|{{1,NULL},{NULL,4}}|{}|||||[1:2][1:2]|{{1,NULL},{NULL,4}}";

#[test]
fn a_matrix_column_reads_writes_and_survives_a_snapshot() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "CREATE TABLE t (id INT NOT NULL, i INT[][], s TEXT[][], b BIGINT[][])",
            "",
        ),
        (
            "INSERT INTO t VALUES (1, '{{1,2,3},{4,5,6}}', '{{a,b},{c,d}}', '{{9999999999,8888888888}}'), (2, '{{1,NULL},{NULL,4}}', '{}', NULL)",
            "",
        ),
        (ROWS, WANT),
        (
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 't'::regclass AND attnum > 1",
            "integer[],text[],bigint[]",
        ),
        (
            "INSERT INTO t VALUES (3, '{{1,2},{3,4,5}}')",
            "ERROR:  22P02: malformed array literal: \"{{1,2},{3,4,5}}\"\nDETAIL:  Multidimensional arrays must have sub-arrays with matching dimensions.",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let cat = spg_storage::Catalog::deserialize(&e.snapshot()).unwrap();
    let mut restored = Engine::restore(cat);
    assert_eq!(run(&mut restored, ROWS), WANT);
}
