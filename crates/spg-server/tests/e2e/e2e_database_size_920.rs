//! 9.2.0 — `pg_database_size` answers for the database it is asked about.
//!
//! It ignored its argument and returned the bytes of the rows held in
//! memory: 0 for a database whose rows had not been touched, and 0 again
//! for a database that does not exist. It now reports the bytes the data
//! file and the write-ahead log occupy, and refuses a database it does not
//! find, by name or by oid, as PostgreSQL 18.6 does.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn database_size_names_a_database() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE big (a int, b text)");
    ok(
        &mut s,
        "INSERT INTO big SELECT g, repeat('x', 100) FROM generate_series(1, 1000) g",
    );
    assert_eq!(
        one(&mut s, "SELECT pg_database_size(current_database()) > 0"),
        "t"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_database_size(oid) > 0 FROM pg_database WHERE datname = current_database()"
        ),
        "t"
    );
    assert_eq!(
        one(&mut s, "SELECT pg_database_size(NULL::name) IS NULL"),
        "t"
    );
    // what the disk holds, not the rows in memory: a dropped table's are gone
    ok(&mut s, "DROP TABLE big");
    assert_eq!(
        one(&mut s, "SELECT pg_database_size(current_database()) > 0"),
        "t"
    );
    for (sql, want) in [
        (
            "SELECT pg_database_size('nope')",
            "3D000 database \"nope\" does not exist",
        ),
        (
            "SELECT pg_database_size(999999)",
            "42704 database with OID 999999 does not exist",
        ),
        (
            "DROP DATABASE nope",
            "3D000 database \"nope\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            field(&e.body, b'P'),
            None,
            "{sql}: PostgreSQL gives no position"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
