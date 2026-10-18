//! 9.2.0 — the privileges on languages, tablespaces, foreign-data wrappers
//! and servers, large objects and built-in functions answer as PostgreSQL
//! 18.6's do. GRANT on a language or tablespace was a no-op and every
//! `has_*` for them answered true; `has_largeobject_privilege` did not
//! exist; `has_function_privilege` could not name a built-in; role names
//! were matched without regard to case and `public` was no role at all.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR:  {code}: {msg}")
        }
    }
}

fn replay(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        // a command PostgreSQL completed answers with its tag
        let tag = !want.is_empty() && want.chars().all(|c| c.is_ascii_uppercase() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

#[test]
fn languages_tablespaces_wrappers_and_servers() {
    replay(OBJPRIV_TEST);
}

#[test]
fn large_objects_roles_and_builtin_functions() {
    replay(OBJPRIV_TEST2);
}

const OBJPRIV_TEST: &[(&str, &str)] = &[
    ("CREATE ROLE bob", "CREATE ROLE"),
    (
        "SELECT oid, lanname, lanacl FROM pg_language ORDER BY oid",
        "12|internal|\n13|c|\n14|sql|\n13647|plpgsql|",
    ),
    (
        "SELECT has_language_privilege('bob', 'sql', 'USAGE'), has_language_privilege('bob', 'c', 'USAGE'), has_language_privilege('sql', 'usage WITH GRANT OPTION'), has_language_privilege('bob', 'sql', 'USAGE WITH GRANT OPTION'), has_language_privilege(14::oid, 'USAGE'), has_language_privilege(999999::oid, 'USAGE'), has_language_privilege('bob', 999999::oid, 'USAGE') IS NULL",
        "t|t|t|f|t|t|t",
    ),
    (
        "SELECT has_language_privilege('nolang', 'USAGE')",
        "ERROR:  42704: language \"nolang\" does not exist",
    ),
    (
        "SELECT has_language_privilege('sql', 'SELECT')",
        "ERROR:  22023: unrecognized privilege type: \"SELECT\"",
    ),
    ("REVOKE USAGE ON LANGUAGE plpgsql FROM PUBLIC", "REVOKE"),
    (
        "GRANT USAGE ON LANGUAGE plpgsql TO bob WITH GRANT OPTION",
        "GRANT",
    ),
    ("GRANT ALL ON LANGUAGE sql TO bob", "GRANT"),
    (
        "SELECT lanname, lanacl FROM pg_language WHERE lanname IN ('plpgsql', 'sql') ORDER BY 1",
        "plpgsql|{postgres=U/postgres,bob=U*/postgres}\nsql|{=U/postgres,postgres=U/postgres,bob=U/postgres}",
    ),
    (
        "SELECT has_language_privilege('public', 'plpgsql', 'USAGE'), has_language_privilege('bob', 'plpgsql', 'USAGE WITH GRANT OPTION')",
        "f|t",
    ),
    (
        "GRANT SELECT ON LANGUAGE sql TO bob",
        "ERROR:  0LP01: invalid privilege type SELECT for language",
    ),
    (
        "GRANT USAGE ON LANGUAGE nolang TO bob",
        "ERROR:  42704: language \"nolang\" does not exist",
    ),
    (
        "REVOKE USAGE ON LANGUAGE internal FROM PUBLIC",
        "ERROR:  42809: language \"internal\" is not trusted\nDETAIL:  GRANT and REVOKE are not allowed on untrusted languages, because only superusers can use untrusted languages.",
    ),
    (
        "SELECT has_tablespace_privilege('pg_global', 'CREATE'), has_tablespace_privilege('bob', 'pg_global', 'CREATE'), has_tablespace_privilege(1663::oid, 'CREATE'), has_tablespace_privilege(99999::oid, 'CREATE'), has_tablespace_privilege('bob', 99999::oid, 'CREATE') IS NULL",
        "t|f|t|t|t",
    ),
    (
        "SELECT has_tablespace_privilege('nots', 'CREATE')",
        "ERROR:  42704: tablespace \"nots\" does not exist",
    ),
    (
        "SELECT has_tablespace_privilege('pg_default', 'USAGE')",
        "ERROR:  22023: unrecognized privilege type: \"USAGE\"",
    ),
    ("GRANT CREATE ON TABLESPACE pg_global TO bob", "GRANT"),
    (
        "GRANT USAGE ON TABLESPACE pg_default TO bob",
        "ERROR:  0LP01: invalid privilege type USAGE for tablespace",
    ),
    (
        "GRANT CREATE ON TABLESPACE nots TO bob",
        "ERROR:  42704: tablespace \"nots\" does not exist",
    ),
    (
        "SELECT spcname, spcacl FROM pg_tablespace ORDER BY oid",
        "pg_default|\npg_global|{postgres=C/postgres,bob=C/postgres}",
    ),
    (
        "SELECT has_tablespace_privilege('bob', 'pg_global', 'CREATE'), has_tablespace_privilege('public', 'pg_global', 'CREATE')",
        "t|f",
    ),
    (
        "SELECT has_foreign_data_wrapper_privilege(99999::oid, 'USAGE'), has_server_privilege(99999::oid, 'USAGE'), has_foreign_data_wrapper_privilege('bob', 99999::oid, 'USAGE') IS NULL, has_server_privilege('bob', 99999::oid, 'USAGE') IS NULL",
        "t|t|t|t",
    ),
    (
        "SELECT has_foreign_data_wrapper_privilege('x', 'SELECT')",
        "ERROR:  42704: foreign-data wrapper \"x\" does not exist",
    ),
    (
        "SELECT has_server_privilege('bob', 'nosrv', 'USAGE')",
        "ERROR:  42704: server \"nosrv\" does not exist",
    ),
    (
        "GRANT USAGE ON FOREIGN DATA WRAPPER nofdw TO bob",
        "ERROR:  42704: foreign-data wrapper \"nofdw\" does not exist",
    ),
    (
        "REVOKE USAGE ON FOREIGN SERVER nosrv FROM bob",
        "ERROR:  42704: server \"nosrv\" does not exist",
    ),
];

const OBJPRIV_TEST2: &[(&str, &str)] = &[
    ("CREATE ROLE bob", "CREATE ROLE"),
    ("SELECT lo_create(7171)", "7171"),
    (
        "SELECT has_largeobject_privilege(7172, 'SELECT') IS NULL, has_largeobject_privilege('bob', 7172, 'SELECT') IS NULL, has_largeobject_privilege('bob', 7171, 'UPDATE'), has_largeobject_privilege(7171, 'select, update with grant option'), has_largeobject_privilege('public', 7171, 'SELECT'), has_largeobject_privilege(0::oid, 7171, 'SELECT')",
        "t|t|f|t|f|f",
    ),
    (
        "SELECT has_largeobject_privilege('bob', 7171, 'USAGE')",
        "ERROR:  22023: unrecognized privilege type: \"USAGE\"",
    ),
    ("GRANT SELECT ON LARGE OBJECT 7171 TO PUBLIC", "GRANT"),
    (
        "SELECT has_largeobject_privilege('bob', 7171, 'SELECT'), has_largeobject_privilege('public', 7171, 'SELECT'), has_largeobject_privilege('bob', 7171, 'UPDATE'), has_largeobject_privilege('bob', 7171, 'SELECT WITH GRANT OPTION')",
        "t|t|f|f",
    ),
    (
        "SELECT has_largeobject_privilege('nobody', 7171, 'SELECT')",
        "ERROR:  42704: role \"nobody\" does not exist",
    ),
    (
        "SELECT has_table_privilege('BOB', 'pg_class', 'SELECT')",
        "ERROR:  42704: role \"BOB\" does not exist",
    ),
    (
        "SELECT has_function_privilege('PUBLIC', 'upper(text)', 'EXECUTE')",
        "ERROR:  42704: role \"PUBLIC\" does not exist",
    ),
    (
        "SELECT pg_has_role('public', 'pg_monitor', 'MEMBER')",
        "ERROR:  42704: role \"public\" does not exist",
    ),
    (
        "SELECT pg_has_role('bob', 'public', 'MEMBER')",
        "ERROR:  42704: role \"public\" does not exist",
    ),
    (
        "SELECT has_function_privilege('bob', 'upper(text)', 'EXECUTE'), has_function_privilege('bob', 'pg_catalog.length(text)', 'EXECUTE'), has_function_privilege('public', 'upper(text)', 'EXECUTE'), has_function_privilege('bob', 'upper(text)', 'EXECUTE WITH GRANT OPTION'), has_function_privilege('postgres', 'upper(text)', 'EXECUTE WITH GRANT OPTION')",
        "t|t|t|f|t",
    ),
    (
        "SELECT has_function_privilege('upper(int)', 'EXECUTE')",
        "ERROR:  42883: function \"upper(int)\" does not exist",
    ),
    (
        "SELECT has_function_privilege('upper', 'EXECUTE')",
        "ERROR:  22P02: expected a left parenthesis",
    ),
    (
        "SELECT has_function_privilege('bob', 'upper(text)', 'USAGE')",
        "ERROR:  22023: unrecognized privilege type: \"USAGE\"",
    ),
    (
        "SELECT has_schema_privilege('public', 'public', 'USAGE'), has_database_privilege('public', current_database(), 'CONNECT'), has_type_privilege('public', 'int4', 'USAGE')",
        "t|t|t",
    ),
    (
        "SELECT has_function_privilege('bob', 'pg_reload_conf()', 'EXECUTE'), has_function_privilege('postgres', 'pg_reload_conf()', 'EXECUTE')",
        "f|t",
    ),
    (
        "SELECT count(*), count(DISTINCT proname) FROM pg_proc WHERE proname IN ('has_largeobject_privilege', 'has_parameter_privilege')",
        "6|2",
    ),
    ("CREATE ROLE admin SUPERUSER", "CREATE ROLE"),
    (
        "SELECT has_largeobject_privilege('admin', 7171, 'UPDATE'), has_largeobject_privilege('admin', 7171, 'SELECT WITH GRANT OPTION')",
        "t|t",
    ),
];
