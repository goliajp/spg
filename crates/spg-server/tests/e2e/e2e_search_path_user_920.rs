//! 9.2.0 — `$user` in the search path is the current role, so after
//! `SET ROLE co` an unqualified name reaches schema `co`, as on PostgreSQL.
//! It was read as the session's login role, and a session that set no path
//! had none. A serial column's sequence, made at its first draw, is found
//! along the path like any other. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn user_in_the_path_follows_set_role() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE co",
        "CREATE SCHEMA co AUTHORIZATION co",
        "CREATE TABLE co.t (a int)",
        "INSERT INTO co.t VALUES (7)",
        "GRANT SELECT ON co.t TO co",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT current_schemas(false)"), "{public}");
    ok(&mut s, "SET ROLE co");
    assert_eq!(
        one(&mut s, "SELECT current_schemas(false), current_schema()"),
        "{co,public}|co"
    );
    assert_eq!(one(&mut s, "SELECT * FROM t"), "7");
    ok(&mut s, "CREATE TABLE t2 (b int)");
    assert_eq!(
        one(
            &mut s,
            "SELECT schemaname FROM pg_tables WHERE tablename = 't2'"
        ),
        "co"
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SELECT current_schemas(false)"), "{public}");
    let _ = child.kill();
}

#[test]
fn a_login_roles_own_schema_comes_first() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let me = one(&mut s, "SELECT current_user");
    ok(&mut s, &format!("CREATE SCHEMA \"{me}\""));
    ok(&mut s, "CREATE TABLE tt_du (a int)");
    assert_eq!(
        one(
            &mut s,
            "SELECT schemaname FROM pg_tables WHERE tablename = 'tt_du'"
        ),
        me
    );
    assert_eq!(
        one(&mut s, "SELECT current_schemas(false)"),
        format!("{{{me},public}}")
    );
    let _ = child.kill();
}

#[test]
fn a_serial_columns_sequence_is_found_behind_another_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA sx",
        "CREATE TABLE t_hk (id serial, a int)",
        "SET search_path = sx, public",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT setval('t_hk_id_seq', 5)"), "5");
    ok(&mut s, "INSERT INTO t_hk (a) VALUES (1)");
    assert_eq!(one(&mut s, "SELECT id FROM t_hk"), "6");
    let _ = child.kill();
}
