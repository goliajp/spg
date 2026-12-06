extern crate std;

use alloc::format;
use core::cell::Cell;

use spg_storage::Value;

use crate::{Engine, QueryResult};

std::thread_local! {
    static TABLE_VISITS: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn record_table_visit() {
    TABLE_VISITS.with(|visits| {
        if let Some(count) = visits.get() {
            visits.set(Some(count + 1));
        }
    });
}

fn table_visits(engine: &mut Engine, sql: &str) -> usize {
    struct Restore(Option<usize>);

    impl Drop for Restore {
        fn drop(&mut self) {
            TABLE_VISITS.set(self.0);
        }
    }

    let _restore = Restore(TABLE_VISITS.replace(Some(0)));
    engine.execute(sql).unwrap();
    TABLE_VISITS.get().unwrap()
}

fn drop_fixture(unrelated: usize) -> Engine {
    let mut engine = Engine::new();
    for i in 0..unrelated {
        engine
            .execute(&format!(
                "CREATE TABLE spare_{i} (a int PRIMARY KEY, b text)"
            ))
            .unwrap();
    }
    for sql in [
        "CREATE TABLE target (a int PRIMARY KEY, b int)",
        "CREATE TABLE log (identity text)",
    ] {
        engine.execute(sql).unwrap();
    }
    engine
}

fn assert_logged(engine: &mut Engine, expected: &str) {
    let QueryResult::Rows { rows, .. } = engine.execute("SELECT identity FROM log").unwrap() else {
        panic!("expected event trigger log rows");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].values[0], Value::text(expected));
}

fn assert_end_trigger_skips_table_visits(sql: &str, tag: &str) {
    let mut engine = drop_fixture(8);
    for setup in [
        "CREATE FUNCTION record_end() RETURNS event_trigger LANGUAGE plpgsql AS $$
         BEGIN PERFORM count(*) FROM pg_event_trigger_ddl_commands();
         INSERT INTO log VALUES (tg_tag); END $$",
        "CREATE EVENT TRIGGER watch_end ON ddl_command_end EXECUTE FUNCTION record_end()",
    ] {
        engine.execute(setup).unwrap();
    }
    assert_eq!(table_visits(&mut engine, sql), 0, "{sql}");
    assert_logged(&mut engine, tag);
}

#[test]
fn ddl_command_end_skips_table_visits_for_drop_column() {
    assert_end_trigger_skips_table_visits("ALTER TABLE target DROP COLUMN b", "ALTER TABLE");
}

#[test]
fn sql_drop_visits_tables_to_report_dropped_objects() {
    for (sql, identity) in [
        ("ALTER TABLE target DROP COLUMN b", "public.target.b"),
        ("DROP TABLE target", "public.target"),
    ] {
        let mut engine = drop_fixture(8);
        for setup in [
            "CREATE FUNCTION record_drop() RETURNS event_trigger LANGUAGE plpgsql AS $$
             BEGIN INSERT INTO log SELECT object_identity FROM pg_event_trigger_dropped_objects()
             WHERE original; END $$",
            "CREATE EVENT TRIGGER watch_drop ON sql_drop EXECUTE FUNCTION record_drop()",
        ] {
            engine.execute(setup).unwrap();
        }
        let visits = table_visits(&mut engine, sql);
        assert!(visits >= 8, "{sql} visited only {visits} registered tables");
        assert_logged(&mut engine, identity);
    }
}

#[test]
fn ddl_command_end_skips_table_visits_for_drop_table() {
    assert_end_trigger_skips_table_visits("DROP TABLE target", "DROP TABLE");
}
