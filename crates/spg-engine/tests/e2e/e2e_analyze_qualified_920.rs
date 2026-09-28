//! 9.2.0 — `ANALYZE sx.t` and `VACUUM sx.t` act on the table in `sx`.
//!
//! The parser read one identifier, so the published 9.1.0 analyzed
//! `public.t` for `ANALYZE sx.t` (measured), and this tree then refused
//! it as `relation "t" does not exist`. PostgreSQL 18.6's answers below.

use crate::e2e_engine_handles_920::{cells, root, write};

#[test]
fn a_qualified_name_names_the_table_in_that_schema() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA sx",
        "CREATE TABLE t (a int)",
        "CREATE TABLE sx.t (a int)",
        "INSERT INTO t VALUES (1), (2)",
        "INSERT INTO sx.t VALUES (3), (4), (5)",
        "ANALYZE sx.t",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(schemaname || '.' || tablename, ' ') FROM pg_stats WHERE tablename = 't'"
        ),
        "sx.t"
    );
    write(&mut a, "VACUUM sx.t");
    write(&mut a, "VACUUM ANALYZE sx.t");
    let err = a
        .enter_write()
        .execute("ANALYZE sx.nosuch")
        .unwrap_err()
        .to_string();
    assert!(err.contains("\"sx.nosuch\""), "{err}");
}
