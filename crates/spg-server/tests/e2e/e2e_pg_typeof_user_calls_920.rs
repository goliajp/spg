//! 9.2.0 — `pg_typeof` of a call to a user function names the type the
//! function declares, as on PostgreSQL 18.6, where the value alone cannot
//! tell it: SPG answered `bigint` for `oid`, `text` for `varchar` and
//! `name`, and `timestamp without time zone` for `timestamptz`.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn pg_typeof_names_a_functions_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok')",
        "CREATE FUNCTION r_oid() RETURNS oid LANGUAGE plpgsql AS $$ BEGIN RETURN 5; END $$",
        "CREATE FUNCTION r_i2() RETURNS smallint LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION r_vc() RETURNS varchar LANGUAGE sql AS 'SELECT ''a'''",
        "CREATE FUNCTION r_tz() RETURNS timestamptz LANGUAGE sql AS 'SELECT ''2020-01-01''::timestamptz'",
        "CREATE FUNCTION r_arr() RETURNS text[] LANGUAGE sql AS 'SELECT ARRAY[''a'']'",
        "CREATE FUNCTION r_enum() RETURNS mood LANGUAGE sql AS 'SELECT ''ok''::mood'",
        "CREATE FUNCTION r_name() RETURNS name LANGUAGE sql AS 'SELECT ''x'''",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(
            &mut s,
            "SELECT pg_typeof(r_oid()), pg_typeof(r_i2()), pg_typeof(r_vc()), pg_typeof(r_tz()), \
             pg_typeof(r_arr()), pg_typeof(r_enum()), pg_typeof(r_name())"
        ),
        "oid|smallint|character varying|timestamp with time zone|text[]|mood|name\n"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
