//! 9.2.0 — `pg_available_extensions()` and
//! `pg_available_extension_versions()` answer as tables, as on PostgreSQL
//! 18.6, and the views of the same names read them. psql's `\dx` joins
//! `pg_available_extensions() ae(name, default_version, comment)`, which
//! answered one NULL column, so `\dx` failed with `column
//! ae.default_version does not exist`. The views also had no comment, and
//! the versions view listed only the default version of each extension.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_extension_functions_answer_as_tables() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    // psql 18's `\dx`
    assert_eq!(
        ok(
            &mut s,
            "SELECT e.extname, e.extversion, ae.default_version, n.nspname, d.description \
             FROM pg_catalog.pg_extension e \
             LEFT JOIN pg_catalog.pg_namespace n ON n.oid = e.extnamespace \
             LEFT JOIN pg_catalog.pg_description d ON d.objoid = e.oid \
             AND d.classoid = 'pg_catalog.pg_extension'::pg_catalog.regclass \
             LEFT JOIN pg_catalog.pg_available_extensions() ae(name, default_version, comment) \
             ON ae.name = e.extname ORDER BY 1"
        ),
        ["plpgsql|1.0|1.0|pg_catalog|PL/pgSQL procedural language"]
    );
    for (sql, want) in [
        (
            "SELECT name, default_version, comment FROM pg_available_extensions() \
             WHERE name = 'hstore'",
            "hstore|1.8|data type for storing sets of (key, value) pairs",
        ),
        (
            "SELECT x.a, x.b FROM pg_available_extensions() x(a, b, c) WHERE x.a = 'plpgsql'",
            "plpgsql|1.0",
        ),
        (
            "SELECT * FROM pg_available_extensions WHERE name = 'plpgsql'",
            "plpgsql|1.0|1.0|PL/pgSQL procedural language",
        ),
        (
            "SELECT string_agg(version, ',' ORDER BY version) FROM pg_available_extension_versions \
             WHERE name = 'hstore'",
            "1.4,1.5,1.6,1.7,1.8",
        ),
        (
            "SELECT installed, superuser, trusted, relocatable, schema, comment \
             FROM pg_available_extension_versions WHERE name = 'plpgsql'",
            "t|t|t|f|pg_catalog|PL/pgSQL procedural language",
        ),
        (
            "SELECT superuser, trusted, relocatable, schema \
             FROM pg_available_extension_versions() WHERE name = 'pgcrypto' AND version = '1.4'",
            "t|t|t|NULL",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
