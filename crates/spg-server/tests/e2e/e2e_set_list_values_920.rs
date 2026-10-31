//! 9.2.0 — a list parameter's value keeps its elements apart, as on
//! PostgreSQL 18.6: `SET search_path = 'a, b'` names one schema `a, b`,
//! shown `"a, b"`, and `ALTER ROLE … SET search_path = a, b` stores both
//! names. SPG split the quoted string into two schemas, and ALTER ROLE
//! kept only the first word of a list.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_quoted_list_element_is_one_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (set, shown) in [
        ("SET search_path = 'a, b'", "\"a, b\""),
        ("SET search_path = a, b", "a, b"),
        ("SET search_path = 'a', 'b'", "a, b"),
        ("SET search_path = \"a, b\", public", "\"a, b\", public"),
        (
            "SET search_path = \"A\", 'B', c, 'select', \"user\", '$user', 'x\"y'",
            "\"A\", \"B\", c, \"select\", \"user\", \"$user\", \"x\"\"y\"",
        ),
        ("SET search_path = ''", "\"\""),
        ("SET datestyle = 'ISO, YMD'", ""),
    ] {
        ok(&mut s, set);
        if !shown.is_empty() {
            assert_eq!(ok(&mut s, "SHOW search_path"), [shown], "{set}");
        }
    }
    assert_eq!(ok(&mut s, "SHOW datestyle"), ["ISO, YMD"]);
    ok(&mut s, "CREATE SCHEMA \"a, b\"");
    ok(&mut s, "CREATE TABLE \"a, b\".t(k int)");
    ok(&mut s, "SET search_path = 'a, b'");
    assert_eq!(ok(&mut s, "SELECT current_schemas(false)"), ["{\"a, b\"}"]);
    ok(&mut s, "INSERT INTO t VALUES (1)");
    assert_eq!(ok(&mut s, "SELECT * FROM \"a, b\".t"), ["1"]);
    ok(&mut s, "SET search_path = \"a, b\", public");
    assert_eq!(
        ok(&mut s, "SELECT current_schemas(false)"),
        ["{\"a, b\",public}"]
    );
    assert_eq!(ok(&mut s, "SELECT current_schema()"), ["a, b"]);
}

#[test]
fn a_role_setting_keeps_every_list_element() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "CREATE ROLE bob");
    let config = "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole";
    ok(&mut s, "ALTER ROLE bob SET search_path = a, b");
    assert_eq!(ok(&mut s, config), ["{\"search_path=a, b\"}"]);
    ok(
        &mut s,
        "ALTER ROLE bob SET search_path = \"A\", 'b c', public",
    );
    assert_eq!(
        ok(&mut s, config),
        ["{\"search_path=\\\"A\\\", \\\"b c\\\", public\"}"]
    );
}

#[test]
fn every_reader_of_the_path_keeps_a_quoted_name_whole() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE t(k int)");
    ok(&mut s, "CREATE VIEW v AS SELECT k FROM t");
    // one schema named `a, public`: public is not on the path
    ok(&mut s, "SET search_path = 'a, public'");
    assert_eq!(
        ok(&mut s, "SELECT pg_get_viewdef('public.v'::regclass)"),
        [" SELECT k\n   FROM public.t;"]
    );
    ok(&mut s, "CREATE SCHEMA x");
    ok(
        &mut s,
        "CREATE FUNCTION x.now() RETURNS int LANGUAGE sql AS 'SELECT 42'",
    );
    // one schema named `x, pg_catalog`: x is not ahead of pg_catalog
    ok(&mut s, "SET search_path = 'x, pg_catalog'");
    assert_eq!(ok(&mut s, "SELECT now() = now()"), ["t"]);
    ok(&mut s, "SET search_path = x, pg_catalog");
    assert_eq!(ok(&mut s, "SELECT now()"), ["42"]);
    // an unquoted entry is lowercased, a quoted one may have spaces after it
    ok(&mut s, "CREATE SCHEMA a");
    ok(&mut s, "SELECT set_config('search_path', 'A', false)");
    assert_eq!(ok(&mut s, "SELECT current_schemas(false)"), ["{a}"]);
    ok(
        &mut s,
        "SELECT set_config('search_path', '\"a\" , public', false)",
    );
    assert_eq!(ok(&mut s, "SELECT current_schemas(false)"), ["{a,public}"]);
}
