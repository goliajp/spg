//! 9.2.0 — MERGE fires its AFTER row triggers as PostgreSQL 18.6 does:
//! once every action is written, in the order the source rows took their
//! actions, each seeing the whole statement's rows. An INSERT action's
//! fired as soon as its row was in, ahead of the UPDATEs' and DELETEs'.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn merge_fires_its_after_triggers_in_source_order_once_all_is_written() {
    check(MERGE_AFTER);
}

const MERGE_AFTER: &[(&str, &str)] = &[
    ("CREATE TABLE log (n serial, msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (id int PRIMARY KEY, v int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log (msg) VALUES (TG_NAME || ':' || TG_OP || ':' || CASE WHEN TG_OP = 'DELETE' THEN OLD.id ELSE NEW.id END || ':' || (SELECT count(*) FROM t)); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER a AFTER INSERT OR UPDATE OR DELETE ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO t VALUES (5, 5), (7, 7)", "INSERT 0 2"),
    ("TRUNCATE log RESTART IDENTITY", "TRUNCATE TABLE"),
    (
        "MERGE INTO t USING (VALUES (8, 80), (5, 50), (6, 60), (7, 0)) s(id, v) ON t.id = s.id WHEN MATCHED AND s.v = 0 THEN DELETE WHEN MATCHED THEN UPDATE SET v = s.v WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v)",
        "MERGE 4",
    ),
    (
        "SELECT string_agg(msg, ' ' ORDER BY n) FROM log",
        "a:INSERT:8:3 a:UPDATE:5:3 a:INSERT:6:3 a:DELETE:7:3",
    ),
    ("SELECT * FROM t ORDER BY id", "5|50\n6|60\n8|80"),
    (
        "MERGE INTO t USING (VALUES (9, 9)) s(id, v) ON t.id = s.id WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.v) RETURNING merge_action(), t.*",
        "INSERT|9|9\nMERGE 1",
    ),
    (
        "SELECT msg FROM log ORDER BY n DESC LIMIT 1",
        "a:INSERT:9:4",
    ),
];
