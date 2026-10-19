//! 9.2.0 — BEFORE row triggers run where PostgreSQL 18.6 runs them: ahead
//! of every check. The row a BEFORE INSERT or UPDATE trigger returns is
//! the one held to NOT NULL, CHECK and the keys and matched against ON
//! CONFLICT; one returned as NULL is neither written nor counted; what a
//! BEFORE DELETE trigger does to referencing rows counts before the key is
//! checked. An ON CONFLICT DO UPDATE row fires BEFORE INSERT, then BEFORE
//! and AFTER UPDATE, and DO NOTHING fires BEFORE INSERT. The triggers ran
//! after the checks (a trigger filling a NOT NULL column was refused, and
//! one changing the key slipped a duplicate past it), and an upsert's
//! conflicting rows fired none.
//!
//! The cases' expected text is PostgreSQL 18.6's output, as psql prints it
//! unaligned; where it was captured without the SQLSTATE, the code is left
//! out of the comparison.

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
                        Value::Null => String::new(),
                        other => spg_engine::eval::value_to_text(other),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        // the count a command tag ends in
        Ok(QueryResult::CommandOk { affected, .. }) => format!("#{affected}"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg);
            // the wire sends DETAIL and the table as fields of their own
            let (main, detail) = msg.split_once(" DETAIL: ").unwrap_or((msg, ""));
            let main = spg_engine::sqlstate::without_table_suffix(&code, main);
            let detail = if detail.is_empty() {
                String::new()
            } else {
                format!("\nDETAIL:  {detail}")
            };
            format!("ERROR:  {code}: {main}{detail}")
        }
    }
}

fn check(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
            let count = want.rsplit(' ').next().filter(|n| n.parse::<u64>().is_ok());
            if let (Some(n), Some(affected)) = (count, got.strip_prefix('#')) {
                assert_eq!(affected, n, "{sql}");
            }
            continue;
        }
        // psql prints a RETURNING's command tag after its rows
        let want = match want.rsplit_once('\n') {
            Some((rows, tag)) if tag.starts_with("INSERT ") && !got.ends_with(tag) => rows,
            _ => want,
        };
        let coded = want.as_bytes().get(13) == Some(&b':');
        let got = match got.strip_prefix("ERROR:  ") {
            Some(rest) if !coded => format!("ERROR:  {}", rest.get(7..).unwrap_or(rest)),
            _ => got,
        };
        assert_eq!(got, want, "{sql}");
    }
}

#[test]
fn a_before_trigger_runs_ahead_of_the_checks() {
    check(BEFORE_ORDER);
}

#[test]
fn an_upsert_fires_the_triggers_of_what_it_did() {
    check(UPSERT_TRIG);
}

#[test]
fn merge_runs_its_before_triggers_ahead_of_the_checks() {
    check(MERGE_ORDER);
}

#[test]
fn a_before_delete_trigger_runs_ahead_of_the_keys() {
    check(DELETE_ORDER);
}

#[test]
fn an_upsert_recomputes_generated_columns_after_its_triggers() {
    check(GEN_UPSERT);
}

const BEFORE_ORDER: &[(&str, &str)] = &[
    (
        "CREATE TABLE x (id int PRIMARY KEY, a int NOT NULL CHECK (a > 0))",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION fix() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.a := coalesce(NEW.a, 5); IF NEW.a < 0 THEN NEW.a := -NEW.a; END IF; IF NEW.id = 0 THEN NEW.id := 100; END IF; RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER fx BEFORE INSERT OR UPDATE ON x FOR EACH ROW EXECUTE FUNCTION fix()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO x VALUES (1, NULL)", "INSERT 0 1"),
    ("INSERT INTO x VALUES (2, -3)", "INSERT 0 1"),
    ("INSERT INTO x VALUES (0, 1)", "INSERT 0 1"),
    (
        "INSERT INTO x VALUES (0, 1)",
        "ERROR:  duplicate key value violates unique constraint \"x_pkey\"\nDETAIL:  Key (id)=(100) already exists.",
    ),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|3\n100|1"),
    ("UPDATE x SET a = NULL WHERE id = 1", "UPDATE 1"),
    ("UPDATE x SET a = -9 WHERE id = 2", "UPDATE 1"),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|9\n100|1"),
];

const UPSERT_TRIG: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) VALUES (TG_NAME || ':' || TG_OP || ':' || coalesce(OLD.v::text, '-') || '>' || coalesce(NEW.v::text, '-')); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b_r BEFORE INSERT OR UPDATE ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER a_r AFTER INSERT OR UPDATE ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (1, 1)", "INSERT 0 1"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 9) ON CONFLICT (id) DO UPDATE SET v = excluded.v + 100",
        "INSERT 0 1",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "a_r:UPDATE:1>109 b_r:INSERT:->9 b_r:UPDATE:1>109",
    ),
    ("SELECT * FROM t ORDER BY id", "1|109"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (2, 2) ON CONFLICT (id) DO UPDATE SET v = 0",
        "INSERT 0 1",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "a_r:INSERT:->2 b_r:INSERT:->2",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 7) ON CONFLICT DO NOTHING",
        "INSERT 0 0",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "b_r:INSERT:->7",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET v = 5 WHERE t.v < 0",
        "INSERT 0 0",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "b_r:INSERT:->5",
    ),
    ("SELECT * FROM t ORDER BY id", "1|109\n2|2"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 3), (3, 3) ON CONFLICT (id) DO UPDATE SET v = t.v + excluded.v",
        "INSERT 0 2",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "a_r:INSERT:->3 a_r:UPDATE:109>112 b_r:INSERT:->3 b_r:INSERT:->3 b_r:UPDATE:109>112",
    ),
    ("SELECT * FROM t ORDER BY id", "1|112\n2|2\n3|3"),
    (
        "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF TG_OP = 'INSERT' THEN NEW.id := NEW.id + 10; END IF; IF NEW.v = 42 THEN RETURN NULL; END IF; RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER a0 BEFORE INSERT OR UPDATE ON t FOR EACH ROW EXECUTE FUNCTION mv()",
        "CREATE TRIGGER",
    ),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 4) ON CONFLICT (id) DO UPDATE SET v = -4",
        "INSERT 0 1",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "a_r:INSERT:->4 b_r:INSERT:->4",
    ),
    ("SELECT * FROM t ORDER BY id", "1|112\n2|2\n3|3\n11|4"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 6) ON CONFLICT (id) DO UPDATE SET v = 42",
        "INSERT 0 0",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY msg) FROM log",
        "b_r:INSERT:->6",
    ),
    ("SELECT * FROM t ORDER BY id", "1|112\n2|2\n3|3\n11|4"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "INSERT INTO t VALUES (2, 42) ON CONFLICT (id) DO UPDATE SET v = 1",
        "INSERT 0 0",
    ),
    ("SELECT string_agg(msg, ' ' ORDER BY msg) FROM log", ""),
    ("SELECT * FROM t ORDER BY id", "1|112\n2|2\n3|3\n11|4"),
    (
        "INSERT INTO t VALUES (5, 5) ON CONFLICT (id) DO UPDATE SET v = 5 RETURNING *",
        "15|5\nINSERT 0 1",
    ),
];

const MERGE_ORDER: &[(&str, &str)] = &[
    (
        "CREATE TABLE x (id int PRIMARY KEY, a int NOT NULL CHECK (a > 0))",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION fix() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.a := abs(coalesce(NEW.a, 5)); IF NEW.id = 0 THEN NEW.id := 100; END IF; IF NEW.a = 42 THEN RETURN NULL; END IF; RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER fx BEFORE INSERT OR UPDATE ON x FOR EACH ROW EXECUTE FUNCTION fix()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO x VALUES (1, 1), (2, 2)", "INSERT 0 2"),
    (
        "MERGE INTO x USING (VALUES (1, NULL::int), (3, -3)) s(id, a) ON x.id = s.id WHEN MATCHED THEN UPDATE SET a = s.a WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.a)",
        "MERGE 2",
    ),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|2\n3|3"),
    (
        "MERGE INTO x USING (VALUES (2, -7), (0, 1)) s(id, a) ON x.id = s.id WHEN MATCHED THEN UPDATE SET a = s.a WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.a)",
        "MERGE 2",
    ),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|7\n3|3\n100|1"),
    (
        "MERGE INTO x USING (VALUES (0, 1)) s(id, a) ON x.id = s.id WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.a)",
        "ERROR:  duplicate key value violates unique constraint \"x_pkey\"\nDETAIL:  Key (id)=(100) already exists.",
    ),
    (
        "MERGE INTO x USING (VALUES (1, 42), (9, 42)) s(id, a) ON x.id = s.id WHEN MATCHED THEN UPDATE SET a = s.a WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.a)",
        "MERGE 0",
    ),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|7\n3|3\n100|1"),
    ("UPDATE x SET a = NULL WHERE id = 1", "UPDATE 1"),
    ("UPDATE x SET a = 42 WHERE id = 2", "UPDATE 0"),
    ("SELECT * FROM x ORDER BY id", "1|5\n2|7\n3|3\n100|1"),
];

const DELETE_ORDER: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE r (pid int REFERENCES p(id))", "CREATE TABLE"),
    (
        "CREATE FUNCTION keep() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.id = 1 THEN RETURN NULL; END IF; RETURN OLD; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER k BEFORE DELETE ON p FOR EACH ROW EXECUTE FUNCTION keep()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO p VALUES (1), (2), (3)", "INSERT 0 3"),
    ("INSERT INTO c VALUES (1), (2)", "INSERT 0 2"),
    ("INSERT INTO r VALUES (1)", "INSERT 0 1"),
    ("DELETE FROM p WHERE id IN (1, 2)", "DELETE 1"),
    (
        "SELECT (SELECT string_agg(id::text, ',' ORDER BY id) FROM p), (SELECT string_agg(pid::text, ',' ORDER BY pid) FROM c)",
        "1,3|1",
    ),
    ("DELETE FROM p WHERE id = 1", "DELETE 0"),
    ("SELECT count(*) FROM p", "2"),
    (
        "CREATE FUNCTION fixd() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN DELETE FROM r WHERE pid = OLD.id; RETURN OLD; END $$",
        "CREATE FUNCTION",
    ),
    ("DROP TRIGGER k ON p", "DROP TRIGGER"),
    (
        "CREATE TRIGGER fd BEFORE DELETE ON p FOR EACH ROW EXECUTE FUNCTION fixd()",
        "CREATE TRIGGER",
    ),
    ("DELETE FROM p WHERE id = 1", "DELETE 1"),
    (
        "SELECT (SELECT count(*) FROM p), (SELECT count(*) FROM r)",
        "1|0",
    ),
    ("CREATE TABLE u (id int PRIMARY KEY, k int)", "CREATE TABLE"),
    (
        "CREATE TABLE uc (k int REFERENCES p(id) ON UPDATE CASCADE)",
        "CREATE TABLE",
    ),
    ("INSERT INTO p VALUES (5)", "INSERT 0 1"),
    ("INSERT INTO uc VALUES (5)", "INSERT 0 1"),
    (
        "CREATE FUNCTION nokey() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER nk BEFORE UPDATE ON p FOR EACH ROW EXECUTE FUNCTION nokey()",
        "CREATE TRIGGER",
    ),
    ("UPDATE p SET id = 6 WHERE id = 5", "UPDATE 0"),
    (
        "SELECT (SELECT string_agg(id::text, ',' ORDER BY id) FROM p), (SELECT string_agg(k::text, ',') FROM uc)",
        "3,5|5",
    ),
];

const GEN_UPSERT: &[(&str, &str)] = &[
    (
        "CREATE TABLE g (id int PRIMARY KEY, v int, w int GENERATED ALWAYS AS (v * 2) STORED)",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION bump() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.v := NEW.v + 1; RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER bu BEFORE UPDATE ON g FOR EACH ROW EXECUTE FUNCTION bump()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO g VALUES (1, 1)", "INSERT 0 1"),
    (
        "INSERT INTO g VALUES (1, 10) ON CONFLICT (id) DO UPDATE SET v = excluded.v",
        "INSERT 0 1",
    ),
    ("SELECT * FROM g", "1|11|22"),
    (
        "INSERT INTO g VALUES (1, 20) ON CONFLICT (id) DO UPDATE SET v = excluded.v RETURNING w",
        "42\nINSERT 0 1",
    ),
];
