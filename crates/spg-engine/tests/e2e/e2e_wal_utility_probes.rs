//! v7.37.17 (17.6 siblings) — WAL utility + admin action probes.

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

/// The control-file readers answer; what they answer is still to match
/// PG (`e2e_wal_functions_920` covers the WAL functions that do).
#[test]
fn control_probes_answer() {
    let mut e = Engine::new();
    for f in &[
        "pg_control_system()",
        "pg_control_recovery()",
        "pg_control_checkpoint()",
        "pg_control_init()",
    ] {
        let sql = format!("SELECT {f}");
        first(&mut e, &sql);
    }
}
