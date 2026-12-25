//! 9.2.0 — what a trigger reads in its transition tables, whichever way its
//! statement wrote the rows: their order and types, OLD beside NEW, for each
//! trigger in turn and for every statement a body runs, as on PostgreSQL 18.6.

use crate::harness_920::check;

#[test]
fn the_rows_come_in_the_order_written_with_their_types() {
    check(ORDER);
}

#[test]
fn old_and_new_are_read_together_and_by_every_trigger_in_turn() {
    check(TURNS);
}

#[test]
fn a_body_writing_the_table_again_still_reads_its_statements_rows() {
    check(AGAIN);
}

#[test]
fn every_statement_form_a_body_runs_reads_them() {
    check(FORMS);
}

#[test]
fn insert_delete_merge_and_upsert_rows() {
    check(KINDS);
}

#[test]
fn rows_a_before_trigger_changed() {
    check(BYROW);
}

#[test]
fn rows_a_foreign_keys_action_wrote() {
    check(KEYS);
}

#[test]
fn a_row_its_own_keys_action_rewrote_is_replaced_once_a_version() {
    check(CYCLE);
}

#[test]
fn the_rows_of_a_statement_on_a_partition() {
    check(PARTS);
}

#[test]
fn a_rollback_to_a_savepoint_takes_what_the_trigger_wrote() {
    check(SAVEPOINT);
}

const ORDER: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    (
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN",
    ),
    ("CREATE TYPE mood AS ENUM ('sad', 'ok')", "CREATE TYPE"),
    (
        "CREATE TABLE t (id int PRIMARY KEY, p pos, m mood, c char(4), s varchar(9), q numeric(6,2), a int[], d date, g int GENERATED ALWAYS AS (id * 2) STORED)",
        "CREATE TABLE",
    ),
    (
        "INSERT INTO t VALUES (3, 1, 'ok', 'ab', 'x', 1.5, '{1,2}', '2026-01-02'), (1, 2, NULL, NULL, 'y', 2, NULL, NULL), (2, 3, 'sad', 'cd', '', NULL, '{}', '2026-01-03')",
        "INSERT 0 3",
    ),
    (
        "CREATE FUNCTION fo() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN FOR r IN SELECT * FROM nt LOOP INSERT INTO log (msg) VALUES (concat_ws('|', r.id, r.p, r.m, r.c, r.s, r.q, r.a, r.d, r.g)); END LOOP; INSERT INTO log (msg) SELECT DISTINCT concat_ws(',', pg_typeof(id), pg_typeof(p), pg_typeof(m), pg_typeof(c), pg_typeof(s), pg_typeof(q), pg_typeof(a), pg_typeof(d), pg_typeof(g)) FROM nt; INSERT INTO log (msg) SELECT 'len ' || string_agg(octet_length(c)::text, ',') || ' ' || count(*) FILTER (WHERE c = 'ab') FROM nt; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER t1 AFTER UPDATE ON t REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fo()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET q = q + 1", "UPDATE 3"),
    (
        "SELECT msg FROM log ORDER BY n",
        "3|1|ok|ab  |x|2.50|{1,2}|2026-01-02|6\n1|2|y|3.00|2\n2|3|sad|cd  ||{}|2026-01-03|4\ninteger,pos,mood,character,character varying,numeric,integer[],date,integer\nlen 4,4 1",
    ),
    ("UPDATE t SET q = 0 WHERE false", "UPDATE 0"),
    ("SELECT count(*), max(n) FROM log", "6|6"),
];

const TURNS: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 10), (2, 20), (3, 30)",
        "INSERT 0 3",
    ),
    (
        "CREATE FUNCTION fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || TG_OP || ' ' || coalesce(string_agg(nt::text, ','), '-') FROM nt; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || TG_OP || ' ' || coalesce(string_agg(ot::text, ','), '-') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || coalesce(string_agg(o.v || '>' || n.v, ',' ORDER BY o.id), '-') FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fr() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || OLD.v || '>' || NEW.v || ' ' || (SELECT sum(v) FROM ot) || ' ' || (SELECT sum(v) FROM nt); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER a_new AFTER UPDATE ON t REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fn()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER b_both AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER c_old AFTER UPDATE ON t REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fold()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER d_new AFTER UPDATE ON t REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fn()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET v = v + 1 WHERE id <> 2", "UPDATE 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "a_new UPDATE (1,11),(3,31)\nb_both 10>11,30>31\nc_old UPDATE (1,10),(3,30)\nd_new UPDATE (1,11),(3,31)",
    ),
    ("TRUNCATE log", "TRUNCATE TABLE"),
    (
        "CREATE TRIGGER e_row AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH ROW EXECUTE FUNCTION fr()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET v = v * 2 WHERE id > 1", "UPDATE 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "e_row 20>40 51 102\ne_row 31>62 51 102\na_new UPDATE (2,40),(3,62)\nb_both 20>40,31>62\nc_old UPDATE (2,20),(3,31)\nd_new UPDATE (2,40),(3,62)",
    ),
];

const AGAIN: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    ("INSERT INTO t VALUES (1, 10), (2, 20)", "INSERT 0 2"),
    (
        "CREATE FUNCTION fw() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT pg_trigger_depth() || ' sees ' || string_agg(o.v || '>' || n.v, ',' ORDER BY id) FROM ot o JOIN nt n USING (id); IF pg_trigger_depth() < 3 THEN UPDATE t SET v = v + 100 WHERE id = 1; DELETE FROM t WHERE id = 7; END IF; INSERT INTO log (msg) SELECT pg_trigger_depth() || ' still ' || string_agg(o.v || '>' || n.v, ',' ORDER BY id) FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER tw AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fw()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET v = v + 1", "UPDATE 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "1 sees 10>11,20>21\n2 sees 11>111\n3 sees 111>211\n3 still 111>211\n2 still 11>111\n1 still 10>11,20>21",
    ),
    ("SELECT * FROM t ORDER BY id", "1|211\n2|21"),
];

const FORMS: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    ("CREATE TABLE k (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    ("CREATE TABLE nt (z int)", "CREATE TABLE"),
    ("INSERT INTO nt VALUES (77)", "INSERT 0 1"),
    ("INSERT INTO k VALUES (1, 0), (2, 0), (3, 0)", "INSERT 0 3"),
    (
        "INSERT INTO t VALUES (1, 10), (2, 20), (3, 30)",
        "INSERT 0 3",
    ),
    (
        "CREATE FUNCTION fm() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE n int; BEGIN UPDATE k SET v = nt.v FROM nt WHERE nt.id = k.id; DELETE FROM k USING nt WHERE nt.id = k.id AND nt.id = 2; MERGE INTO k USING nt ON k.id = nt.id WHEN MATCHED THEN UPDATE SET v = k.v + nt.v WHEN NOT MATCHED THEN INSERT VALUES (nt.id, -1); EXECUTE 'INSERT INTO log (msg) SELECT ''dyn '' || count(*) FROM nt'; SELECT count(*) INTO n FROM nt a, nt b WHERE a.id < b.id; INSERT INTO log (msg) VALUES ('pairs ' || n || ' ' || (SELECT max(v) FROM nt)); INSERT INTO log (msg) WITH x AS (SELECT * FROM nt WHERE v > 11) SELECT 'with ' || count(*) FROM x WHERE EXISTS (SELECT 1 FROM nt WHERE nt.id = x.id); PERFORM 1 FROM nt WHERE v = 11; IF FOUND THEN INSERT INTO log (msg) VALUES ('found'); END IF; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER tm AFTER UPDATE ON t REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fm()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET v = v + 1 WHERE id < 3", "UPDATE 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "dyn 2\npairs 1 21\nwith 1\nfound",
    ),
    ("SELECT * FROM k ORDER BY id", "1|22\n2|-1\n3|0"),
    ("SELECT * FROM nt", "77"),
];

const KINDS: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || TG_OP || ' ' || coalesce(string_agg(nt::text, ','), '-') FROM nt; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || TG_OP || ' ' || coalesce(string_agg(ot::text, ','), '-') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || coalesce(string_agg(o.v || '>' || n.v, ',' ORDER BY o.id), '-') FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER i AFTER INSERT ON t REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fn()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER u AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER d AFTER DELETE ON t REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fold()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (3, 30), (1, 10)", "INSERT 0 2"),
    (
        "INSERT INTO t SELECT g, g FROM generate_series(5, 7) g",
        "INSERT 0 3",
    ),
    (
        "INSERT INTO t VALUES (1, 11), (8, 80), (3, 33) ON CONFLICT (id) DO UPDATE SET v = excluded.v",
        "INSERT 0 3",
    ),
    ("DELETE FROM t WHERE id IN (5, 7)", "DELETE 2"),
    (
        "MERGE INTO t USING (VALUES (1, 100), (9, 90), (3, 0)) s(id, v) ON t.id = s.id WHEN MATCHED AND s.v = 0 THEN DELETE WHEN MATCHED THEN UPDATE SET v = s.v WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)",
        "MERGE 3",
    ),
    (
        "UPDATE t SET v = v + 1 WHERE id = 1 RETURNING OLD.v, NEW.v",
        "100|101\nUPDATE 1",
    ),
    (
        "SELECT msg FROM log ORDER BY n",
        "i INSERT (3,30),(1,10)\ni INSERT (5,5),(6,6),(7,7)\nu 10>11,30>33\ni INSERT (8,80)\nd DELETE (5,5),(7,7)\nd DELETE (3,33)\nu 11>100\ni INSERT (9,90)\nu 100>101",
    ),
];

const BYROW: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "INSERT INTO t VALUES (1, 10), (2, 20), (3, 30)",
        "INSERT 0 3",
    ),
    (
        "CREATE FUNCTION bf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.id = 2 THEN RETURN NULL; END IF; NEW.v := NEW.v * 2; RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || coalesce(string_agg(o.v || '>' || n.v, ',' ORDER BY o.id), '-') FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER b BEFORE UPDATE ON t FOR EACH ROW EXECUTE FUNCTION bf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER u AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET v = v + 1", "UPDATE 2"),
    ("SELECT msg FROM log ORDER BY n", "u 10>22,30>62"),
    ("SELECT * FROM t ORDER BY id", "1|22\n2|20\n3|62"),
];

const KEYS: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (id int PRIMARY KEY, v int REFERENCES p ON DELETE CASCADE ON UPDATE CASCADE)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE e (id int PRIMARY KEY, v int REFERENCES p ON DELETE SET NULL ON UPDATE CASCADE)",
        "CREATE TABLE",
    ),
    ("INSERT INTO p VALUES (1), (2), (3)", "INSERT 0 3"),
    (
        "INSERT INTO c VALUES (10, 1), (11, 1), (12, 2)",
        "INSERT 0 3",
    ),
    ("INSERT INTO e VALUES (20, 1), (21, 3)", "INSERT 0 2"),
    (
        "CREATE FUNCTION fold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || TG_OP || ' ' || coalesce(string_agg(ot::text, ','), '-') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_NAME || ' ' || coalesce(string_agg(o.v || '>' || coalesce(n.v, 0), ',' ORDER BY o.id), '-') FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER cd AFTER DELETE ON c REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fold()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER cu AFTER UPDATE ON c REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER cv AFTER UPDATE ON c REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER eu AFTER UPDATE ON e REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    ("UPDATE p SET id = 7 WHERE id = 1", "UPDATE 1"),
    (
        "SELECT msg FROM log ORDER BY msg",
        "cu 1>7,1>7\ncv 1>7,1>7\neu 1>7",
    ),
    ("TRUNCATE log", "TRUNCATE TABLE"),
    ("DELETE FROM p WHERE id = 7", "DELETE 1"),
    (
        "SELECT msg FROM log ORDER BY msg",
        "cd DELETE (10,7),(11,7)\neu 7>0",
    ),
];

const CYCLE: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    (
        "CREATE TABLE t (id int PRIMARY KEY, p int REFERENCES t ON UPDATE CASCADE, v int)",
        "CREATE TABLE",
    ),
    (
        "INSERT INTO t VALUES (1, 1, 0), (2, 1, 0), (3, NULL, 0)",
        "INSERT 0 3",
    ),
    (
        "CREATE FUNCTION fo() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT concat_ws(',', id, p, v) FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER u AFTER UPDATE ON t REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fo()",
        "CREATE TRIGGER",
    ),
    ("UPDATE t SET id = id + 10, v = 5 WHERE id = 1", "UPDATE 1"),
    (
        "SELECT count(*) > 1, count(*) - count(DISTINCT msg) FROM log",
        "t|0",
    ),
    ("SELECT * FROM t ORDER BY id", "2|11|0\n3||0\n11|11|5"),
];

const PARTS: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    (
        "CREATE TABLE t (id int, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE t1 PARTITION OF t FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE t2 PARTITION OF t FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_OP || ' ' || count(*) || ' ' || coalesce(string_agg(nt::text, ',' ORDER BY id), '-') FROM nt; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT TG_OP || ' ' || count(*) || ' ' || coalesce(string_agg(ot::text, ',' ORDER BY id), '-') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) SELECT 'both ' || (SELECT string_agg(ot::text, ',' ORDER BY id) FROM ot) || ' ' || (SELECT string_agg(nt::text, ',' ORDER BY id) FROM nt); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER i AFTER INSERT ON t2 REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fn()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER u AFTER UPDATE ON t2 REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER d AFTER DELETE ON t2 REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fold()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t2 VALUES (12, 1), (11, 2)", "INSERT 0 2"),
    ("INSERT INTO t VALUES (1, 1), (13, 5)", "INSERT 0 2"),
    ("UPDATE t2 SET v = v + 1", "UPDATE 3"),
    ("UPDATE t SET v = v + 1", "UPDATE 4"),
    ("DELETE FROM t2 WHERE id > 11", "DELETE 2"),
    (
        "SELECT msg FROM log ORDER BY n",
        "INSERT 2 (11,2),(12,1)\nboth (11,2),(12,1),(13,5) (11,3),(12,2),(13,6)\nDELETE 2 (12,3),(13,7)",
    ),
];

const SAVEPOINT: &[(&str, &str)] = &[
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    ("INSERT INTO t VALUES (1, 10), (2, 20)", "INSERT 0 2"),
    (
        "CREATE FUNCTION fb() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT string_agg(o.v || '>' || n.v, ',' ORDER BY id) FROM ot o JOIN nt n USING (id); IF (SELECT max(v) FROM nt) > 1000 THEN RAISE EXCEPTION 'too much'; END IF; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER u AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fb()",
        "CREATE TRIGGER",
    ),
    ("BEGIN", "BEGIN"),
    ("UPDATE t SET v = v + 1", "UPDATE 2"),
    ("SAVEPOINT s", "SAVEPOINT"),
    ("UPDATE t SET v = v + 5", "UPDATE 2"),
    ("SELECT msg FROM log", "10>11,20>21\n11>16,21>26"),
    ("ROLLBACK TO s", "ROLLBACK"),
    ("SELECT msg FROM log", "10>11,20>21"),
    (
        "UPDATE t SET v = v + 2000",
        "ERROR:  too much\nCONTEXT:  PL/pgSQL function fb() line 1 at RAISE",
    ),
    ("ROLLBACK TO s", "ROLLBACK"),
    ("UPDATE t SET v = v + 2", "UPDATE 2"),
    ("COMMIT", "COMMIT"),
    ("SELECT msg FROM log", "10>11,20>21\n11>13,21>23"),
    ("SELECT * FROM t ORDER BY id", "1|13\n2|23"),
];
