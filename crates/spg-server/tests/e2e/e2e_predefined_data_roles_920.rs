//! 9.2.0 — membership in `pg_read_all_data` reads every table, view and
//! sequence and uses every schema; `pg_write_all_data` inserts, updates and
//! deletes in every table and updates every sequence; row security still
//! applies. SPG granted the membership and gave nothing, `pg_read_server_files`
//! and two other predefined roles could not be granted at all, and a refusal
//! named a table with its schema. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

fn refuses(s: &mut std::net::TcpStream, sql: &str, message: &str) {
    let (_, got, _) = refused(s, sql);
    assert_eq!(got, message, "{sql}");
}

#[test]
fn predefined_roles_read_and_write_all_data() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE rr",
        "CREATE ROLE ww",
        "GRANT pg_read_all_data, pg_read_server_files TO rr",
        "GRANT pg_write_all_data TO ww",
        "CREATE SCHEMA sx",
        "CREATE TABLE sx.t (a int)",
        "INSERT INTO sx.t VALUES (1), (2)",
        "CREATE VIEW sx.v AS SELECT a FROM sx.t",
        "CREATE SEQUENCE sx.q",
        "CREATE TABLE rl (a int)",
        "INSERT INTO rl VALUES (1), (2)",
        "ALTER TABLE rl ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p1 ON rl FOR SELECT USING (a = 1)",
        "SET ROLE rr",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT a FROM sx.t ORDER BY 1"), "1,2");
    assert_eq!(one(&mut s, "SELECT a FROM sx.v ORDER BY 1"), "1,2");
    assert_eq!(one(&mut s, "SELECT a FROM rl"), "1");
    refuses(
        &mut s,
        "SELECT nextval('sx.q')",
        "permission denied for sequence q",
    );
    refuses(
        &mut s,
        "INSERT INTO sx.t VALUES (3)",
        "permission denied for table t",
    );
    refuses(
        &mut s,
        "CREATE TABLE sx.n (a int)",
        "permission denied for schema sx",
    );
    // reading a server file also takes EXECUTE on lo_import, PUBLIC's no more
    refuses(
        &mut s,
        "SELECT lo_import('/nonexistent/x')",
        "permission denied for function lo_import",
    );
    for sql in [
        "RESET ROLE",
        "SET ROLE ww",
        "INSERT INTO sx.t VALUES (3)",
        "SELECT nextval('sx.q')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, message) in [
        (
            "UPDATE sx.t SET a = 4 WHERE a = 3",
            "permission denied for table t",
        ),
        ("SELECT a FROM sx.t", "permission denied for table t"),
        ("TRUNCATE sx.t", "permission denied for table t"),
    ] {
        refuses(&mut s, sql, message);
    }
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SELECT count(*) FROM sx.t"), "3");
    child.kill().unwrap();
    child.wait().unwrap();
}
