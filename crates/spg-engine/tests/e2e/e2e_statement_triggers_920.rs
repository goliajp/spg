//! 9.2.0 — `FOR EACH STATEMENT` triggers fire, as PostgreSQL 18.6 fires
//! them: once per statement on the table it names, a row or none, BEFORE
//! ones first and AFTER ones last, both kinds for `INSERT … ON CONFLICT DO
//! UPDATE` and MERGE, TRUNCATE's per table, a cascading delete's on the
//! child once, and a COPY's once around all its rows. They were accepted
//! and never fired.
//!
//! The cases' expected text is PostgreSQL 18.6's output, as psql prints it
//! unaligned.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(|v| match v {
                        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        other => spg_engine::eval::value_to_text(other),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR:  {code}: {msg}")
        }
    }
}

#[test]
fn statement_triggers_fire_as_postgres_fires_them() {
    let mut e = Engine::new();
    for (sql, want) in CASES {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

fn logged(e: &mut Engine) -> String {
    let out = run(e, "SELECT msg FROM log ORDER BY n");
    run(e, "TRUNCATE log RESTART IDENTITY");
    out
}

fn with_log() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE log (n serial, msg text)",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log (msg) VALUES (TG_NAME || ':' || TG_OP || ':' || TG_WHEN); \
         RETURN NULL; END $$",
        "CREATE TABLE t (a int)",
        "CREATE TRIGGER t_b BEFORE INSERT ON t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER t_a AFTER INSERT ON t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
    ] {
        run(&mut e, sql);
    }
    e
}

/// A COPY is one INSERT to its statement triggers (PostgreSQL 18.6: the
/// BEFORE once ahead of its rows, the AFTER once behind them).
#[test]
fn a_copy_fires_its_insert_triggers_once() {
    let mut e = with_log();
    let options = spg_sql::ast::CopyOptions::default();
    e.copy_from_buffer("t", None, &options, "1\n2\n3\n")
        .unwrap();
    assert_eq!(logged(&mut e), "t_b:INSERT:BEFORE\nt_a:INSERT:AFTER");
    assert_eq!(run(&mut e, "SELECT count(*) FROM t"), "3");
    // the rows after it fire their own again
    run(&mut e, "INSERT INTO t VALUES (4)");
    assert_eq!(logged(&mut e), "t_b:INSERT:BEFORE\nt_a:INSERT:AFTER");
}

/// The statement a COPY is logged as holds its table's INSERT triggers
/// only inside a transaction, and a COMMIT fires what it still holds.
#[test]
fn a_held_copy_cannot_skip_its_after_triggers() {
    let mut e = with_log();
    let refused = run(&mut e, "COPY t STATEMENT TRIGGERS BEFORE");
    assert!(refused.contains("transaction blocks"), "{refused}");
    for sql in [
        "BEGIN",
        "COPY t STATEMENT TRIGGERS BEFORE",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO t VALUES (2)",
        "COMMIT",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(logged(&mut e), "t_b:INSERT:BEFORE\nt_a:INSERT:AFTER");
    for sql in [
        "BEGIN",
        "COPY t STATEMENT TRIGGERS BEFORE",
        "ROLLBACK",
        "INSERT INTO t VALUES (3)",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(logged(&mut e), "t_b:INSERT:BEFORE\nt_a:INSERT:AFTER");
    // only a role that may insert into the table may fire its triggers so
    for sql in [
        "CREATE ROLE nobody",
        "GRANT INSERT ON log TO nobody",
        "SET ROLE nobody",
        "BEGIN",
    ] {
        run(&mut e, sql);
    }
    let refused = run(&mut e, "COPY t STATEMENT TRIGGERS BEFORE");
    assert!(refused.starts_with("ERROR:  42501"), "{refused}");
}

const CASES: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) VALUES (TG_TABLE_NAME || ':' || TG_NAME || ':' || TG_OP || ':' || TG_WHEN || ':' || TG_LEVEL); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "CREATE TRIGGER b_s BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE ON t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER a_s AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE ON t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (1, 1), (2, 2)", "INSERT 0 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:INSERT:BEFORE:STATEMENT\nt:a_s:INSERT:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("UPDATE t SET v = v + 1 WHERE id = 1", "UPDATE 1"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:UPDATE:BEFORE:STATEMENT\nt:a_s:UPDATE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("UPDATE t SET v = 0 WHERE false", "UPDATE 0"),
    ("DELETE FROM t WHERE false", "DELETE 0"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:UPDATE:BEFORE:STATEMENT\nt:a_s:UPDATE:AFTER:STATEMENT\nt:b_s:DELETE:BEFORE:STATEMENT\nt:a_s:DELETE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 9) ON CONFLICT (id) DO UPDATE SET v = 9",
        "INSERT 0 1",
    ),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:INSERT:BEFORE:STATEMENT\nt:b_s:UPDATE:BEFORE:STATEMENT\nt:a_s:UPDATE:AFTER:STATEMENT\nt:a_s:INSERT:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 9) ON CONFLICT DO NOTHING",
        "INSERT 0 0",
    ),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:INSERT:BEFORE:STATEMENT\nt:a_s:INSERT:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("DELETE FROM t WHERE id = 2", "DELETE 1"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:DELETE:BEFORE:STATEMENT\nt:a_s:DELETE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("TRUNCATE t", "TRUNCATE TABLE"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:TRUNCATE:BEFORE:STATEMENT\nt:a_s:TRUNCATE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("SELECT msg FROM log ORDER BY n", ""),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "MERGE INTO t USING (VALUES (5, 50), (6, 60)) s(id, v) ON t.id = s.id WHEN MATCHED THEN UPDATE SET v = s.v WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)",
        "MERGE 2",
    ),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:INSERT:BEFORE:STATEMENT\nt:b_s:UPDATE:BEFORE:STATEMENT\nt:a_s:UPDATE:AFTER:STATEMENT\nt:a_s:INSERT:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    (
        "CREATE TRIGGER c_s AFTER DELETE ON c FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO p VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO c VALUES (1)", "INSERT 0 1"),
    ("DELETE FROM p", "DELETE 1"),
    (
        "SELECT msg FROM log ORDER BY n",
        "c:c_s:DELETE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "CREATE TRIGGER pt_s AFTER INSERT ON pt FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER pt1_s AFTER INSERT ON pt1 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO pt VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO pt1 VALUES (2)", "INSERT 0 1"),
    (
        "SELECT msg FROM log ORDER BY n",
        "pt:pt_s:INSERT:AFTER:STATEMENT\npt1:pt1_s:INSERT:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("SELECT msg FROM log ORDER BY n", ""),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "SELECT tgname, tgtype FROM pg_trigger WHERE tgrelid = 't'::regclass ORDER BY 1",
        "a_s|60\nb_s|62",
    ),
    (
        "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgname = 'b_s'",
        "CREATE TRIGGER b_s BEFORE INSERT OR DELETE OR UPDATE OR TRUNCATE ON public.t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
    ),
    ("SELECT msg FROM log ORDER BY n", ""),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("CREATE TABLE p2 (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c2 (pid int REFERENCES p2 ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE d2 (pid int REFERENCES p2 ON DELETE SET NULL)",
        "CREATE TABLE",
    ),
    (
        "CREATE TRIGGER c2_b BEFORE DELETE ON c2 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER c2_a AFTER DELETE ON c2 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER d2_a AFTER UPDATE ON d2 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER p2_b BEFORE DELETE ON p2 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER p2_a AFTER DELETE ON p2 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO p2 VALUES (1), (2), (3)", "INSERT 0 3"),
    ("INSERT INTO c2 VALUES (1), (1), (2)", "INSERT 0 3"),
    ("DELETE FROM p2 WHERE id IN (1, 2, 3)", "DELETE 3"),
    (
        "SELECT msg FROM log ORDER BY n",
        "p2:p2_b:DELETE:BEFORE:STATEMENT\nc2:c2_b:DELETE:BEFORE:STATEMENT\np2:p2_a:DELETE:AFTER:STATEMENT\nc2:c2_a:DELETE:AFTER:STATEMENT\nd2:d2_a:UPDATE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("DELETE FROM p2 WHERE false", "DELETE 0"),
    (
        "SELECT msg FROM log ORDER BY n",
        "p2:p2_b:DELETE:BEFORE:STATEMENT\np2:p2_a:DELETE:AFTER:STATEMENT",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    ("CREATE TABLE t3 (a int)", "CREATE TABLE"),
    (
        "CREATE TRIGGER t3_s AFTER TRUNCATE ON t3 FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("TRUNCATE t, t3", "TRUNCATE TABLE"),
    (
        "SELECT msg FROM log ORDER BY n",
        "t:b_s:TRUNCATE:BEFORE:STATEMENT\nt:a_s:TRUNCATE:AFTER:STATEMENT\nt3:t3_s:TRUNCATE:AFTER:STATEMENT",
    ),
    (
        "SELECT tgname, tgtype FROM pg_trigger WHERE tgrelid = 't'::regclass ORDER BY 1",
        "a_s|60\nb_s|62",
    ),
];
