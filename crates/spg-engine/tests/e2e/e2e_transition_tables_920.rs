//! 9.2.0 — transition tables, as on PostgreSQL 18.6: an AFTER trigger
//! declared `REFERENCING OLD TABLE AS o NEW TABLE AS n` reads the rows its
//! statement removed and wrote as the relations o and n, from its queries,
//! its loops and its statements; a statement writing no row still fires
//! with them empty; a row trigger with them fires once the statement is
//! done, every row there; an upsert and MERGE fill each event's own. The
//! clause was a syntax error. pg_trigger and pg_get_triggerdef show them,
//! and what PostgreSQL refuses is refused with its codes.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn transition_tables_hold_what_the_statement_changed() {
    check(TRANSITION);
}

#[test]
fn every_statement_kind_fills_its_transition_tables() {
    check(TRANSITION2);
}

#[test]
fn a_with_insert_reads_its_ctes_in_values_subqueries() {
    check(CTE_INSERT);
}

const TRANSITION: &[(&str, &str)] = &[
    ("CREATE TABLE w (id int, v int)", "CREATE TABLE"),
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION ins_s() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'ins:' || count(*) || ':' || coalesce(sum(v), 0) FROM newrows; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION upd_s() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'upd:' || string_agg(o.v || '>' || n.v, ',' ORDER BY o.id) FROM oldrows o JOIN newrows n USING (id); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION del_s() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'del:' || string_agg(id::text, ',' ORDER BY id) FROM gone; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION ins_r() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'row:' || NEW.id || ':' || count(*) FROM newrows; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER t_ins AFTER INSERT ON w REFERENCING NEW TABLE AS newrows FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_upd AFTER UPDATE ON w REFERENCING OLD TABLE AS oldrows NEW TABLE AS newrows FOR EACH STATEMENT EXECUTE FUNCTION upd_s()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_del AFTER DELETE ON w REFERENCING OLD TABLE gone FOR EACH STATEMENT EXECUTE FUNCTION del_s()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_row AFTER INSERT ON w REFERENCING NEW TABLE AS newrows FOR EACH ROW EXECUTE FUNCTION ins_r()",
        "CREATE TRIGGER",
    ),
    (
        "INSERT INTO w VALUES (1, 10), (2, 20), (3, 30)",
        "INSERT 0 3",
    ),
    ("UPDATE w SET v = v + 1 WHERE id < 3", "UPDATE 2"),
    ("DELETE FROM w WHERE id > 1", "DELETE 2"),
    ("INSERT INTO w SELECT 9, 9 WHERE false", "INSERT 0 0"),
    (
        "SELECT msg FROM log",
        "row:1:3\nrow:2:3\nrow:3:3\nins:3:60\nupd:10>11,20>21\ndel:2,3\nins:0:0",
    ),
    (
        "SELECT tgname, tgoldtable, tgnewtable FROM pg_trigger WHERE tgrelid = 'w'::regclass ORDER BY 1",
        "t_del|gone|\nt_ins||newrows\nt_row||newrows\nt_upd|oldrows|newrows",
    ),
    (
        "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgname = 't_upd'",
        "CREATE TRIGGER t_upd AFTER UPDATE ON public.w REFERENCING OLD TABLE AS oldrows NEW TABLE AS newrows FOR EACH STATEMENT EXECUTE FUNCTION upd_s()",
    ),
    (
        "CREATE TRIGGER bad1 BEFORE INSERT ON w REFERENCING NEW TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  transition table name can only be specified for an AFTER trigger",
    ),
    (
        "CREATE TRIGGER bad2 AFTER DELETE ON w REFERENCING NEW TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  NEW TABLE can only be specified for an INSERT or UPDATE trigger",
    ),
    (
        "CREATE TRIGGER bad3 AFTER INSERT ON w REFERENCING OLD TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  OLD TABLE can only be specified for a DELETE or UPDATE trigger",
    ),
    (
        "CREATE TRIGGER bad4 AFTER INSERT OR UPDATE ON w REFERENCING NEW TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  transition tables cannot be specified for triggers with more than one event",
    ),
    (
        "CREATE TRIGGER bad5 AFTER UPDATE OF v ON w REFERENCING NEW TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  transition tables cannot be specified for triggers with column lists",
    ),
    (
        "CREATE TRIGGER bad6 AFTER UPDATE ON w REFERENCING NEW TABLE AS x NEW TABLE AS y FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  NEW TABLE cannot be specified multiple times",
    ),
    (
        "CREATE TRIGGER bad7 AFTER UPDATE ON w REFERENCING OLD TABLE AS x NEW TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION ins_s()",
        "ERROR:  OLD TABLE name and NEW TABLE name cannot be the same",
    ),
    (
        "CREATE TRIGGER bad8 AFTER INSERT ON w REFERENCING NEW ROW AS x FOR EACH ROW EXECUTE FUNCTION ins_s()",
        "ERROR:  ROW variable naming in the REFERENCING clause is not supported\nHINT:  Use OLD TABLE or NEW TABLE for naming transition tables.",
    ),
    (
        "SELECT * FROM newrows",
        "ERROR:  relation \"newrows\" does not exist",
    ),
];

const TRANSITION2: &[(&str, &str)] = &[
    ("CREATE TABLE w (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION fi() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE r record; s text := ''; n int; BEGIN FOR r IN SELECT * FROM nt ORDER BY id LOOP s := s || r.id || '=' || r.v || ' '; END LOOP; n := (SELECT count(*) FROM nt); PERFORM 1 FROM nt; INSERT INTO log VALUES (TG_OP || ' ' || n || ': ' || s); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fu() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'upd ' || string_agg(o.id || ':' || o.v || '>' || n.v, ',' ORDER BY o.id) FROM ot o JOIN nt n ON n.id = o.id; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE FUNCTION fd() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log SELECT 'del ' || coalesce(string_agg(id::text, ',' ORDER BY id), '-') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER ti AFTER INSERT ON w REFERENCING NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fi()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER tu AFTER UPDATE ON w REFERENCING OLD TABLE AS ot NEW TABLE AS nt FOR EACH STATEMENT EXECUTE FUNCTION fu()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER td AFTER DELETE ON w REFERENCING OLD TABLE AS ot FOR EACH STATEMENT EXECUTE FUNCTION fd()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO w VALUES (1, 1), (2, 2)", "INSERT 0 2"),
    (
        "INSERT INTO w VALUES (2, 20), (3, 30) ON CONFLICT (id) DO UPDATE SET v = excluded.v",
        "INSERT 0 2",
    ),
    (
        "MERGE INTO w USING (VALUES (1, 100), (4, 40), (3, 0)) s(id, v) ON w.id = s.id WHEN MATCHED AND s.v = 0 THEN DELETE WHEN MATCHED THEN UPDATE SET v = s.v WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)",
        "MERGE 3",
    ),
    ("DELETE FROM w WHERE false", "DELETE 0"),
    (
        "SELECT msg FROM log",
        "INSERT 2: 1=1 2=2 \nupd 2:2>20\nINSERT 1: 3=30 \ndel 3\nupd 1:1>100\nINSERT 1: 4=40 \ndel -",
    ),
    ("SELECT * FROM w ORDER BY id", "1|100\n2|20\n4|40"),
    (
        "CREATE TRIGGER tt AFTER TRUNCATE ON w REFERENCING OLD TABLE AS x FOR EACH STATEMENT EXECUTE FUNCTION fd()",
        "ERROR:  TRUNCATE triggers with transition tables are not supported",
    ),
    (
        "CREATE TRIGGER tc AFTER INSERT ON w REFERENCING NEW TABLE AS ti FOR EACH STATEMENT EXECUTE FUNCTION fi()",
        "CREATE TRIGGER",
    ),
];

const CTE_INSERT: &[(&str, &str)] = &[
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    (
        "WITH n AS (SELECT 1 AS a UNION ALL SELECT 2) INSERT INTO log VALUES ((SELECT count(*) FROM n)::text)",
        "INSERT 0 1",
    ),
    (
        "WITH n AS (SELECT 1 AS a) INSERT INTO log SELECT 'q' || count(*) FROM n",
        "INSERT 0 1",
    ),
    ("SELECT msg FROM log ORDER BY 1", "2\nq1"),
];
