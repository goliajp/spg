//! A parameter PostgreSQL 18.6 compiles with one value and runs with
//! another: `pg_settings.boot_val` shows the first, `setting`, `reset_val`
//! and `current_setting` the second. SPG had one value for both, so
//! `max_stack_depth` booted at 2048 (PG: 100) and the buffer pools sized
//! from `shared_buffers` ran at their compiled `-1` / `0`. Expected values
//! are PostgreSQL 18.6's with its default `shared_buffers`.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
        panic!("{sql}: no rows");
    };
    let cell = |v: &Value| match v {
        Value::Text(t) => t.to_string(),
        other => format!("{other:?}"),
    };
    rows.iter()
        .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join("|"))
        .collect()
}

#[test]
fn a_parameter_boots_at_its_compiled_value_and_runs_at_its_own() {
    let mut e = Engine::new();
    let settings = "select name, setting, reset_val, boot_val from pg_settings where name in \
        ('commit_timestamp_buffers', 'huge_pages_status', 'io_max_concurrency', \
         'max_stack_depth', 'subtransaction_buffers', 'transaction_buffers', 'wal_buffers') \
        order by name";
    assert_eq!(
        rows(&mut e, settings),
        [
            "commit_timestamp_buffers|32|32|0",
            "huge_pages_status|off|off|unknown",
            "io_max_concurrency|64|64|-1",
            "max_stack_depth|2048|2048|100",
            "subtransaction_buffers|32|32|0",
            "transaction_buffers|32|32|0",
            "wal_buffers|512|512|-1",
        ]
    );
    let shown = "select current_setting('wal_buffers'), current_setting('transaction_buffers'), \
        current_setting('io_max_concurrency'), current_setting('max_stack_depth')";
    assert_eq!(rows(&mut e, shown), ["4MB|256kB|64|2MB"]);
}
