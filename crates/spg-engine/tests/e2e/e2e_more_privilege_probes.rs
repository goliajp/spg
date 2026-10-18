//! v7.37.17 (17.6 siblings) — has_any_column_privilege /
//! has_server_privilege / has_foreign_data_wrapper_privilege /
//! has_parameter_privilege / pg_has_role.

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
fn extended_privilege_probes_return_true() {
    let mut e = Engine::new();
    // v7.39 (read01 round 58) — has_any_column_privilege answers from the
    // table's ACL now, so the table has to exist (PG errors otherwise); the
    // session is the owner here, which is what makes it `true`.
    e.execute("CREATE TABLE users(id int)").unwrap();
    for f in &[
        "has_any_column_privilege('users', 'SELECT')",
        "has_parameter_privilege('work_mem', 'SET')",
        "pg_has_role('admin', 'MEMBER')",
        "pg_has_role('admin', 'admin', 'MEMBER')",
    ] {
        let sql = format!("SELECT {f}");
        match first(&mut e, &sql) {
            spg_storage::Value::Bool(true) => {}
            other => panic!("SELECT {f}: got {other:?}"),
        }
    } // SPG has no foreign-data wrappers or servers: a name is refused, as
    // PostgreSQL 18.6 refuses one it does not have
    for (f, msg) in [
        (
            "has_server_privilege('srv1', 'USAGE')",
            "server \"srv1\" does not exist",
        ),
        (
            "has_foreign_data_wrapper_privilege('fdw1', 'USAGE')",
            "foreign-data wrapper \"fdw1\" does not exist",
        ),
    ] {
        let err = e.execute(&format!("SELECT {f}")).unwrap_err();
        assert_eq!(spg_engine::sqlstate::error_to_wire(&err).1, msg);
    }
}
