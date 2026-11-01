//! v7.37.17 (17.6 siblings) — pg_available_extensions +
//! extension_version + pg_load_extension probes.

use spg_engine::{Engine, QueryResult};

fn first(e: &mut Engine, sql: &str) -> spg_storage::Value<'static> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows[0].values[0].clone()
}

#[test]
fn extension_introspection_returns_null() {
    let mut e = Engine::new();
    // 9.2.0 — these two answer their rows, as PG 18.6 does
    for f in &[
        "pg_available_extensions()",
        "pg_available_extension_versions()",
    ] {
        let sql = format!("SELECT count(*) > 0 FROM (SELECT {f}) s");
        assert_eq!(first(&mut e, &sql), spg_storage::Value::Bool(true), "{sql}");
    }
    for f in &[
        "pg_extension_update_paths('pgcrypto')",
        "pg_load_extension('pgcrypto')",
        "pg_extension_check_version('pgcrypto')",
        "extension_version('pgcrypto')",
        "pg_visible_in_snapshot_txid(1)",
    ] {
        let sql = format!("SELECT {f}");
        assert!(
            matches!(first(&mut e, &sql), spg_storage::Value::Null),
            "SELECT {f} should be NULL"
        );
    }
}

/// v8.0 — the void-returning members that used to sit in the NULL list
/// above. Measured on PG 18.6: each is typed `void`, and void is not
/// NULL, so `IS NULL` is `f` and `pg_typeof` names it.
#[test]
fn extension_probes_void_members_return_void() {
    let mut e = Engine::new();
    {
        let f = &r#"pg_extension_config_dump('pg_class', 'WHERE oid > 100')"#;
        let sql = format!("SELECT {f}");
        assert!(
            matches!(first(&mut e, &sql), spg_storage::Value::Void),
            "SELECT {f} should be void"
        );
    }
}
