//! 9.2.0 — a vacuum asked inside a statement waits for the statement's end.
//!
//! On a handle whose writes vacuum their table as they end, a statement run
//! by a trigger, a rule or a function removed versions the calling statement
//! still read, and moved rows it held the positions of: it answered with
//! rows missing, left rows unchanged, or failed with an internal error.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) -> String {
    let done = e.enter_write().execute(sql);
    let QueryResult::Rows { rows, .. } = done.unwrap_or_else(|x| panic!("{sql}: {x:?}")) else {
        return String::new();
    };
    let row = |r: &spg_storage::Row| {
        let cells = r.values.iter().map(spg_engine::eval::value_to_text);
        cells.collect::<Vec<_>>().join(":")
    };
    rows.iter().map(row).collect::<Vec<_>>().join(",")
}

fn dead(e: &mut Engine, table: &str) -> u64 {
    let s = e.enter_read();
    s.catalog().get(table).expect("the table").dead_rows()
}

/// How often `t` was vacuumed by the writes themselves.
fn fired(e: &mut Engine) -> u64 {
    let sql = "SELECT autovacuum_count FROM pg_stat_user_tables WHERE relname = 't'";
    run(e, sql).parse().expect("a count")
}

/// `t` with rows of the given ids, all `'old'`, and `other` to write to.
fn with_rows(ids: &str) -> Engine {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    run(&mut e, "CREATE TABLE other (i int)");
    let fill = format!("INSERT INTO t SELECT g, 'old' FROM {ids}");
    run(&mut e, &fill);
    e
}

/// `t` updated with no vacuum after it until the next write that asks for
/// one finds enough dead rows, and at least as many as live ones.
fn leave_dead_rows(e: &mut Engine) {
    e.enter_write().set_autovacuum(false);
    while dead(e, "t") < 1000 {
        run(e, "UPDATE t SET name = 'mid'");
    }
    e.enter_write().set_autovacuum(true);
    assert_eq!(fired(e), 0);
}

fn trigger_writing_t(e: &mut Engine) {
    run(
        e,
        "CREATE FUNCTION wr() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN UPDATE t SET name = 'new'; RETURN NULL; END $$",
    );
    run(
        e,
        "CREATE TRIGGER w AFTER INSERT ON other FOR EACH ROW EXECUTE FUNCTION wr()",
    );
}

/// The vacuum ran, once the statement had ended.
fn vacuumed_at_the_end(e: &mut Engine) {
    assert!(fired(e) >= 1, "nothing vacuumed t");
    assert_eq!(dead(e, "t"), 0, "the statement's dead rows stay");
}

#[test]
fn a_vacuum_asked_by_a_trigger_waits_for_the_statement() {
    let mut e = with_rows("generate_series(1, 1500) g");
    trigger_writing_t(&mut e);
    let sql = "WITH x AS (INSERT INTO other VALUES (1) RETURNING i) \
               SELECT count(*), count(*) FILTER (WHERE name = 'old'), \
               (SELECT max(i) FROM x) FROM t";
    assert_eq!(run(&mut e, sql), "1500:1500:1");
    let new = "SELECT count(*) FROM t WHERE name = 'new'";
    assert_eq!(run(&mut e, new), "1500");
    vacuumed_at_the_end(&mut e);
}

#[test]
fn a_vacuum_asked_by_a_rule_waits_for_the_statement() {
    let mut e = with_rows("generate_series(1, 1500) g");
    run(
        &mut e,
        "CREATE RULE r AS ON INSERT TO other DO ALSO UPDATE t SET name = 'new'",
    );
    let sql = "INSERT INTO other VALUES (1) \
               RETURNING (SELECT count(*) FROM t WHERE name = 'old')";
    assert_eq!(run(&mut e, sql), "1500");
    vacuumed_at_the_end(&mut e);
}

#[test]
fn a_vacuum_asked_while_a_merge_moves_rows_waits() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE TABLE p (id int, k int, name text) PARTITION BY RANGE (k)",
    );
    run(
        &mut e,
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
    );
    run(
        &mut e,
        "CREATE TABLE p2 PARTITION OF p FOR VALUES FROM (10) TO (20)",
    );
    run(
        &mut e,
        "INSERT INTO p SELECT g, CASE WHEN g <= 1000 THEN 1 ELSE 11 END, 'old' \
         FROM generate_series(1, 1100) g",
    );
    run(
        &mut e,
        "MERGE INTO p USING p AS s ON p.id = s.id + 1000 OR (p.id = s.id AND p.k < 10) \
         WHEN MATCHED AND p.k < 10 THEN UPDATE SET k = 12 \
         WHEN MATCHED THEN UPDATE SET name = 'seen'",
    );
    let sql = "SELECT count(*), count(*) FILTER (WHERE name = 'seen') FROM p2";
    assert_eq!(run(&mut e, sql), "1100:100");
}

#[test]
fn a_function_writing_per_row_updates_every_row() {
    let mut e = with_rows("generate_series(1, 100) g");
    run(&mut e, "CREATE TABLE log (i int)");
    run(
        &mut e,
        "CREATE FUNCTION f(i int) RETURNS text LANGUAGE plpgsql VOLATILE AS $$ \
         BEGIN INSERT INTO log VALUES (i); RETURN 'n' || i; END $$",
    );
    leave_dead_rows(&mut e);
    run(&mut e, "UPDATE t SET name = f(id)");
    let sql = "SELECT count(*), count(*) FILTER (WHERE name = 'n' || id) FROM t";
    assert_eq!(run(&mut e, sql), "100:100");
    assert_eq!(run(&mut e, "SELECT count(*) FROM log"), "100");
    vacuumed_at_the_end(&mut e);
}

#[test]
fn a_before_trigger_writing_its_table_leaves_the_rows_in_place() {
    let mut e = with_rows("generate_series(-1500, 1500) g WHERE g <> 0");
    run(
        &mut e,
        "CREATE FUNCTION twin() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN UPDATE t SET name = name WHERE id = -NEW.id; RETURN NEW; END $$",
    );
    leave_dead_rows(&mut e);
    run(
        &mut e,
        "CREATE TRIGGER w BEFORE UPDATE ON t FOR EACH ROW WHEN (NEW.id > 0) \
         EXECUTE FUNCTION twin()",
    );
    run(&mut e, "UPDATE t SET name = 'new' WHERE id > 0");
    let sql = "SELECT count(*), count(*) FILTER (WHERE id > 0 AND name = 'new'), \
               count(*) FILTER (WHERE id < 0 AND name <> 'new') FROM t";
    assert_eq!(run(&mut e, sql), "3000:1500:1500");
    vacuumed_at_the_end(&mut e);
}

/// No vacuum: the second update of a row takes the versions no reader needs
/// out of its key's index entries, and RETURNING reads as the statement began.
#[test]
fn a_trigger_writing_a_row_twice_leaves_what_returning_reads() {
    let mut e = with_rows("generate_series(1, 1500) g");
    e.enter_write().set_autovacuum(false);
    run(
        &mut e,
        "CREATE FUNCTION twice() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN UPDATE t SET name = 'new' WHERE id = 2; \
         UPDATE t SET name = 'newer' WHERE id = 2; RETURN NEW; END $$",
    );
    run(
        &mut e,
        "CREATE TRIGGER w BEFORE INSERT ON other FOR EACH ROW EXECUTE FUNCTION twice()",
    );
    let name = "SELECT name FROM t WHERE id = 2";
    let sql = format!("INSERT INTO other VALUES (1) RETURNING ({name})");
    assert_eq!(run(&mut e, &sql), "old");
    assert_eq!(run(&mut e, name), "newer");
}

/// The block puts the search path back before the statement ends.
#[test]
fn a_vacuum_that_waited_finds_the_table_its_write_named() {
    let mut e = Engine::new();
    for ddl in [
        "CREATE SCHEMA s1",
        "CREATE SCHEMA s2",
        "CREATE TABLE t (id int PRIMARY KEY, name text)",
        "CREATE TABLE s1.t (id int PRIMARY KEY, name text)",
        "CREATE TABLE s2.t (id int PRIMARY KEY, name text)",
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
        "INSERT INTO s1.t SELECT g, 'old' FROM generate_series(1, 1500) g",
        "INSERT INTO s2.t SELECT g, 'old' FROM generate_series(1, 1500) g",
    ] {
        run(&mut e, ddl);
    }
    e.enter_write().set_autovacuum(false);
    run(&mut e, "UPDATE t SET name = 'mid'");
    e.enter_write().set_autovacuum(true);
    run(
        &mut e,
        "DO $$ BEGIN SET LOCAL search_path TO s1; UPDATE t SET name = 'new'; \
         SET LOCAL search_path TO s2; DELETE FROM t; END $$",
    );
    let stats = "SELECT schemaname, n_dead_tup, autovacuum_count \
                 FROM pg_stat_user_tables WHERE relname = 't' ORDER BY schemaname";
    assert_eq!(run(&mut e, stats), "public:1500:0,s1:0:1,s2:0:1");
    let count = "SELECT count(*) FROM s1.t WHERE name = 'new'";
    assert_eq!(run(&mut e, count), "1500");
}
