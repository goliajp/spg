//! 9.2.0 — a COPY Boolean option takes `on`, as PostgreSQL 18.6 does.
//! `on` lexes as a keyword and was a syntax error at the `)` after it, so
//! `pgbench -i` from PostgreSQL 15 on (`COPY … WITH (FREEZE ON)`) and any
//! `HEADER ON` failed. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_from_wire_round250::copy_in;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_copy_boolean_option_takes_on() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE cf (a int, b text)");
    for (sql, data, tag) in [
        (
            "COPY cf FROM STDIN WITH (FORMAT csv, HEADER on)",
            "a,b\n1,x\n2,y\n",
            "COPY 2",
        ),
        (
            "COPY cf FROM STDIN WITH (FORMAT csv, HEADER off)",
            "3,z\n",
            "COPY 1",
        ),
        ("COPY cf FROM STDIN WITH (FREEZE off)", "4\tw\n", "COPY 1"),
    ] {
        assert_eq!(copy_in(&mut s, sql, data).as_deref(), Ok(tag), "{sql}");
    }
    // pgbench -i: the table is truncated in the transaction that loads it
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE cf");
    assert_eq!(
        copy_in(
            &mut s,
            "COPY cf FROM STDIN WITH (FREEZE ON)",
            "5\tv\n6\tu\n"
        )
        .as_deref(),
        Ok("COPY 2")
    );
    ok(&mut s, "COMMIT");
    assert_eq!(
        one(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM cf"),
        "5,6"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
