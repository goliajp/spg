//! 9.2.0 — outside a transaction block, the local settings a write's
//! AFTER row triggers and key actions make end before the rest of its
//! statement reads on, as PostgreSQL 18.6 ends them, but for a plain SET
//! made after them; and a body that moves the search path does not move
//! the statement's own tables. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use crate::e2e_local_setting_in_body_920::{check, engine};
use spg_engine::Engine;

#[test]
fn what_runs_after_a_write_does_not_reach_its_result() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE tl (a int)",
        "CREATE FUNCTION trg_l() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('my.x', 'loc' || new.a, true); RETURN NULL; END$$",
        "CREATE TRIGGER l AFTER INSERT ON tl FOR EACH ROW EXECUTE FUNCTION trg_l()",
        "CREATE FUNCTION trg_d() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('my.x', 'del' || old.a, true); RETURN NULL; END$$",
        "CREATE TABLE tm (a int PRIMARY KEY, b int)",
        "CREATE TRIGGER lm AFTER INSERT OR UPDATE ON tm FOR EACH ROW EXECUTE FUNCTION trg_l()",
        "CREATE TABLE par (id int PRIMARY KEY)",
        "CREATE TABLE kid (id int REFERENCES par ON DELETE CASCADE)",
        "CREATE FUNCTION trg_k() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('my.x', 'kid' || old.id, true); RETURN old; END$$",
        "CREATE TRIGGER k BEFORE DELETE ON kid FOR EACH ROW EXECUTE FUNCTION trg_k()",
        "INSERT INTO par VALUES (1)",
        "INSERT INTO kid VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            (
                "INSERT INTO tl VALUES (1), (2) RETURNING 'U4', a, current_setting('my.x')",
                "U4|1|0\nU4|2|0",
            ),
            (
                "UPDATE tl SET a = a + 10 WHERE a = 1 RETURNING 'U5', a, current_setting('my.x')",
                "U5|11|0",
            ),
            (
                "CREATE TRIGGER lu AFTER UPDATE ON tl FOR EACH ROW EXECUTE FUNCTION trg_l()",
                "",
            ),
            (
                "UPDATE tl SET a = a + 10 WHERE a = 2 RETURNING 'U6', a, current_setting('my.x')",
                "U6|12|0",
            ),
            (
                "CREATE TRIGGER ld AFTER DELETE ON tl FOR EACH ROW EXECUTE FUNCTION trg_d()",
                "",
            ),
            (
                "DELETE FROM tl WHERE a = 11 RETURNING 'U7', a, current_setting('my.x')",
                "U7|11|0",
            ),
            (
                "WITH x AS (INSERT INTO tl VALUES (5) RETURNING a) \
                 SELECT 'U9', a, current_setting('my.x') FROM x",
                "U9|5|0",
            ),
            (
                "INSERT INTO tm VALUES (1, 1) ON CONFLICT (a) DO UPDATE SET b = 2 \
                 RETURNING 'U11', a, current_setting('my.x')",
                "U11|1|0",
            ),
            (
                "INSERT INTO tm VALUES (1, 1) ON CONFLICT (a) DO UPDATE SET b = 2 \
                 RETURNING 'U12', a, current_setting('my.x')",
                "U12|1|0",
            ),
            (
                "MERGE INTO tm USING (VALUES (1)) v(a) ON tm.a = v.a \
                 WHEN MATCHED THEN UPDATE SET b = 3 RETURNING 'U13', tm.a, current_setting('my.x')",
                "U13|1|0",
            ),
            (
                "DELETE FROM par RETURNING id, current_setting('my.x')",
                "1|0",
            ),
            ("SELECT current_setting('my.x')", "0"),
        ],
    );
    // what reads before the write's AFTER row triggers, and one trigger after another
    for sql in [
        "CREATE TABLE tk (a int PRIMARY KEY, b int)",
        "CREATE TABLE lg (t text)",
        "CREATE FUNCTION trg_g() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         INSERT INTO lg VALUES (tg_name || ' sees ' || current_setting('my.x')); \
         PERFORM set_config('my.x', tg_name || tg_op, true); RETURN NULL; END$$",
        "CREATE TRIGGER a1 AFTER INSERT ON tk FOR EACH ROW EXECUTE FUNCTION trg_g()",
        "CREATE TRIGGER a2 AFTER INSERT ON tk FOR EACH ROW EXECUTE FUNCTION trg_g()",
        "CREATE TRIGGER s9 AFTER INSERT ON tk FOR EACH STATEMENT EXECUTE FUNCTION trg_g()",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            (
                "INSERT INTO tk VALUES (1, 1) RETURNING 'V1', a, current_setting('my.x')",
                "V1|1|0",
            ),
            (
                "SELECT t FROM lg ORDER BY ctid",
                "a1 sees 0\na2 sees a1INSERT\ns9 sees a2INSERT",
            ),
            ("TRUNCATE lg", ""),
            (
                "CREATE FUNCTION trg_b() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN PERFORM set_config('my.x', 'before' || new.a, true); RETURN new; END$$",
                "",
            ),
            (
                "CREATE TRIGGER b1 BEFORE INSERT ON tk FOR EACH ROW EXECUTE FUNCTION trg_b()",
                "",
            ),
            (
                "WITH x AS (INSERT INTO tk VALUES (5, 1) RETURNING a) \
                 SELECT 'V7', a, current_setting('my.x') FROM x",
                "V7|5|before5",
            ),
            ("DROP TRIGGER b1 ON tk", ""),
            (
                "CREATE FUNCTION f_loc() RETURNS int LANGUAGE plpgsql AS \
                 $$BEGIN PERFORM set_config('my.x', 'fn', true); RETURN 9; END$$",
                "",
            ),
            (
                "WITH x AS (INSERT INTO tk VALUES (6, f_loc()) RETURNING a) \
                 SELECT 'V8', a, current_setting('my.x') FROM x",
                "V8|6|fn",
            ),
            ("SELECT current_setting('my.x')", "0"),
        ],
    );
}

// the statement's own tables were found when it began; a body moving the
// path does not move them
#[test]
fn a_statement_keeps_its_own_names_when_a_body_moves_the_path() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE d (id int)",
        "INSERT INTO public.d VALUES (1), (2), (3), (4), (5), (6), (7), (8)",
        "CREATE FUNCTION f_path() RETURNS int LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('search_path', 'nowhere', true); RETURN 1; END$$",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('search_path', 'nowhere', true); \
         IF tg_op = 'DELETE' THEN RETURN old; END IF; RETURN new; END$$",
        "CREATE TRIGGER tg BEFORE INSERT OR UPDATE OR DELETE ON d \
         FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE TABLE plain (id int)",
        "INSERT INTO plain VALUES (1), (2)",
    ] {
        e.execute(sql).unwrap();
    }
    let path = ("SHOW search_path", "\"$user\", public");
    let explain = run(
        &mut e,
        "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF, BUFFERS OFF) \
         DELETE FROM d WHERE id = 3",
    );
    assert_eq!(
        explain.lines().next(),
        Some("Delete on d (actual rows=0.00 loops=1)"),
        "{explain}"
    );
    check(
        &mut e,
        &[
            path,
            (
                "WITH x AS (DELETE FROM d WHERE id <= 2 RETURNING id) SELECT 'A', count(*) FROM x",
                "A|2",
            ),
            path,
            (
                "INSERT INTO d VALUES (100), (101) RETURNING 'B', id",
                "B|100\nB|101",
            ),
            path,
            (
                "UPDATE d SET id = id + 1000 WHERE id = 4 RETURNING 'C', id",
                "C|1004",
            ),
            path,
            (
                "DELETE FROM d WHERE id IN (5, 6) RETURNING 'D', id",
                "D|5\nD|6",
            ),
            path,
            (
                "SELECT 'F', f_path(), to_regclass('plain') IS NULL",
                "F|1|t",
            ),
            path,
            (
                "SELECT 'G', (SELECT count(*) FROM plain), f_path(), (SELECT count(*) FROM plain p2)",
                "G|2|1|2",
            ),
            path,
        ],
    );
    let mut e = engine();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p ON DELETE CASCADE)",
        "INSERT INTO p VALUES (1)",
        "INSERT INTO c VALUES (1, 1), (2, 1)",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN PERFORM set_config(''search_path'', ''nowhere'', true); RETURN old; END'",
        "CREATE TRIGGER tg BEFORE DELETE ON c FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE TABLE d (id int PRIMARY KEY)",
        "INSERT INTO d VALUES (1), (2)",
        "CREATE TRIGGER tg BEFORE DELETE ON d FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE TABLE e (id int PRIMARY KEY)",
        "INSERT INTO e VALUES (1), (2)",
        "CREATE TRIGGER tg BEFORE UPDATE ON e FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE TABLE f (id int PRIMARY KEY)",
        "CREATE TRIGGER tg BEFORE INSERT ON f FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE FUNCTION trg_t2() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN PERFORM set_config(''search_path'', ''nowhere'', true); \
         PERFORM 1 FROM t2; RETURN old; END'",
        "CREATE TABLE k (id int)",
        "CREATE TRIGGER tg BEFORE INSERT ON k FOR EACH ROW EXECUTE FUNCTION trg_t2()",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            ("DELETE FROM p WHERE id = 1", ""),
            ("SELECT count(*) FROM c", "0"),
            ("DELETE FROM d", ""),
            ("SELECT count(*) FROM d", "0"),
            ("UPDATE e SET id = id + 10", ""),
            ("SELECT id FROM e ORDER BY 1", "1\n2"),
            ("INSERT INTO f VALUES (1), (2)", ""),
            ("SELECT id FROM f", ""),
            // the body still finds names along the path it moved
            (
                "INSERT INTO k VALUES (1), (2)",
                "ERROR:  42P01: relation \"t2\" does not exist",
            ),
            path,
        ],
    );
}

// a plain SET after a SET LOCAL of the name in an AFTER row trigger keeps
// its value past a write whose statement reads on after it
#[test]
fn a_plain_set_after_a_local_one_in_an_after_trigger_stays() {
    let mut e = engine();
    for (t, body) in [
        ("w1", "SET LOCAL my.x = 'a'; SET my.x = 'b';"),
        (
            "w2",
            "PERFORM set_config('my.x', 'a', true); PERFORM set_config('my.x', 'b', false);",
        ),
        ("w3", "SET my.x = 'b'; SET LOCAL my.x = 'a';"),
        (
            "w4",
            "SET LOCAL work_mem = '1MB'; SET work_mem = '2MB'; SET LOCAL my.x = 'l';",
        ),
        (
            "w5",
            "SET LOCAL my.x = 'a'; IF new.a = 2 THEN SET my.x = 'b'; END IF;",
        ),
    ] {
        for sql in [
            format!("CREATE TABLE {t} (a int PRIMARY KEY, b int)"),
            format!(
                "CREATE FUNCTION f_{t}() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN {body} RETURN NULL; END$$"
            ),
            format!(
                "CREATE TRIGGER lp AFTER INSERT OR UPDATE ON {t} \
                 FOR EACH ROW EXECUTE FUNCTION f_{t}()"
            ),
        ] {
            e.execute(&sql).unwrap();
        }
    }
    let _ = e.take_notices();
    let after = |e: &mut Engine| {
        let v = run(
            e,
            "SELECT current_setting('my.x'), current_setting('work_mem')",
        );
        e.execute("SET my.x = '0'").unwrap();
        e.execute("RESET work_mem").unwrap();
        v
    };
    for (t, want) in [
        ("w1", "b|4MB"),
        ("w2", "b|4MB"),
        ("w3", "b|4MB"),
        ("w4", "0|2MB"),
    ] {
        for (sql, rows) in [
            (format!("INSERT INTO {t} VALUES (1, 1)"), ""),
            (
                format!(
                    "MERGE INTO {t} USING (VALUES (1)) s(a) ON {t}.a = s.a \
                     WHEN MATCHED THEN UPDATE SET b = 2 RETURNING {t}.a"
                ),
                "1",
            ),
            (
                format!("WITH x AS (INSERT INTO {t} VALUES (3, 1) RETURNING a) SELECT a FROM x"),
                "3",
            ),
            (
                format!("WITH x AS (UPDATE {t} SET b = 9 WHERE a = 3 RETURNING a) SELECT a FROM x"),
                "3",
            ),
            (format!("INSERT INTO {t} VALUES (4, 1) RETURNING a"), "4"),
        ] {
            assert_eq!(run(&mut e, &sql), rows, "{sql}");
            assert_eq!(after(&mut e), want, "after {sql}");
        }
    }
    assert_eq!(
        run(
            &mut e,
            "WITH x AS (INSERT INTO w5 VALUES (1, 1), (2, 1), (3, 1) RETURNING a) SELECT a FROM x"
        ),
        "1\n2\n3"
    );
    assert_eq!(after(&mut e), "b|4MB", "w5");
    let warned = e.take_notices();
    assert!(warned.is_empty(), "{warned:?}");
}
