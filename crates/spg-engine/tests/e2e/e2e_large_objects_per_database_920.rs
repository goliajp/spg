//! 9.2.0 — each database has its own large objects, as on PostgreSQL
//! 18.6, where the login role is the bootstrap superuser; here it is
//! `admin`. They were one set for every database: another database read
//! them, `lo_unlink` in one removed the other's, and a number taken in
//! one could not be used in another. A large object's owner, privileges
//! and comment are its database's too; `COMMENT ON LARGE OBJECT` was
//! taken and dropped.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn each_database_has_its_own_large_objects() {
    check(PER_DATABASE);
}

/// REASSIGN OWNED reaches the session database's; an unlinked object's
/// comment goes with it; a renamed database keeps its objects.
#[test]
fn reassign_unlink_and_rename() {
    check(REASSIGN);
    check(UNLINK_AND_RENAME);
}

const PER_DATABASE: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("select lo_create(4242)", "4242"),
    ("select lo_put(4242, 0, 'hello')", ""),
    ("select lo_get(4242)", "\\x68656c6c6f"),
    ("grant select on large object 4242 to ro", "GRANT"),
    ("alter large object 4242 owner to ro", "ALTER LARGE OBJECT"),
    ("comment on large object 4242 is 'in postgres'", "COMMENT"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select count(*) from pg_largeobject_metadata", "0"),
    (
        "select lo_get(4242)",
        "ERROR:  large object 4242 does not exist",
    ),
    ("select lo_create(4242)", "4242"),
    ("select lo_put(4242, 0, 'world')", ""),
    ("select lo_get(4242)", "\\x776f726c64"),
    (
        "select lomowner::regrole, lomacl from pg_largeobject_metadata",
        "admin|",
    ),
    ("select obj_description(4242, 'pg_largeobject')", ""),
    ("select lo_unlink(4242)", "1"),
    ("select count(*) from pg_largeobject_metadata", "0"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  1 object in database postgres",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("select lo_get(4242)", "\\x68656c6c6f"),
    (
        "select lomowner::regrole, lomacl from pg_largeobject_metadata",
        "ro|{ro=rw/ro}",
    ),
    (
        "select obj_description(4242, 'pg_largeobject')",
        "in postgres",
    ),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of large object 4242",
    ),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    ("select lo_create(4243)", "4243"),
    ("set spg.database = 'postgres'", "SET"),
    ("select count(*) from pg_largeobject_metadata", "1"),
    ("drop database r2", "DROP DATABASE"),
    ("create database r2", "CREATE DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    ("select count(*) from pg_largeobject_metadata", "0"),
    ("set spg.database = 'postgres'", "SET"),
    ("select lo_unlink(4242)", "1"),
    ("drop owned by ro", "DROP OWNED"),
    ("drop role ro", "DROP ROLE"),
];

const REASSIGN: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rn login", "CREATE ROLE"),
    ("select lo_create(4242)", "4242"),
    ("alter large object 4242 owner to ro", "ALTER LARGE OBJECT"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select lo_create(4242)", "4242"),
    ("alter large object 4242 owner to ro", "ALTER LARGE OBJECT"),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select lomowner::regrole from pg_largeobject_metadata",
        "rn",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select lomowner::regrole from pg_largeobject_metadata",
        "ro",
    ),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select lomowner::regrole from pg_largeobject_metadata",
        "rn",
    ),
    ("select lo_unlink(4242)", "1"),
    ("set spg.database = 'r'", "SET"),
    ("select lo_unlink(4242)", "1"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop role ro, rn", "DROP ROLE"),
];

const UNLINK_AND_RENAME: &[(&str, &str)] = &[
    ("select lo_create(4242)", "4242"),
    ("comment on large object 4242 is 'first'", "COMMENT"),
    ("select lo_unlink(4242)", "1"),
    ("select lo_create(4242)", "4242"),
    ("select obj_description(4242, 'pg_largeobject')", ""),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select lo_create(4244)", "4244"),
    ("select lo_put(4244, 0, 'kept')", ""),
    ("comment on large object 4244 is 'in r'", "COMMENT"),
    ("set spg.database = 'postgres'", "SET"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select lo_get(4244), obj_description(4244, 'pg_largeobject')",
        "\\x6b657074|in r",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select count(*) from pg_largeobject_metadata where oid = 4244",
        "0",
    ),
    ("select lo_unlink(4242)", "1"),
];
