//! 9.2.0 — REPLICA IDENTITY, recorded and enforced as PostgreSQL 18.6 does:
//! DEFAULT, FULL, NOTHING or USING INDEX in pg_class.relreplident and
//! pg_index.indisreplident; an index refused unless unique, immediate,
//! plain and over NOT NULL columns; and an UPDATE or DELETE of a table a
//! publication publishes that change for refused before it runs when the
//! table has no replica identity, or when the publication's row filter or
//! column list does not fit it. Partitions, inheritance children, views,
//! MERGE and ON CONFLICT DO UPDATE are checked on the table written.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>` with its DETAIL or HINT, a
//! command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg).to_string();
            format!("ERROR:  {code}: {msg}")
        }
    }
}

fn replay(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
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

#[test]
fn replica_identity_is_recorded_and_enforced() {
    replay(IDENTITY);
}

#[test]
fn every_table_a_statement_writes_is_checked() {
    replay(REACH);
}

/// MySQL's `ALTER TABLE … RENAME INDEX` keeps a renamed index the identity,
/// as PostgreSQL's `ALTER INDEX … RENAME` does.
#[test]
fn an_index_renamed_the_mysql_way_stays_the_identity() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ri (id int NOT NULL, v int)",
        "CREATE UNIQUE INDEX ri_id ON ri (id)",
        "ALTER TABLE ri REPLICA IDENTITY USING INDEX ri_id",
    ] {
        run(&mut e, sql);
    }
    e.set_mysql_dialect(true);
    e.execute("ALTER TABLE ri RENAME INDEX ri_id TO ri_key")
        .unwrap();
    e.set_mysql_dialect(false);
    assert_eq!(
        run(&mut e, "SELECT pg_get_replica_identity_index('ri')"),
        "ri_key"
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT relreplident FROM pg_class WHERE relname = 'ri'"
        ),
        "i"
    );
}

const IDENTITY: &[(&str, &str)] = &[
    (
        "CREATE TABLE t1 (id int PRIMARY KEY, a int, b text)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE t2 (a int, b text)", "CREATE TABLE"),
    (
        "CREATE TABLE t3 (id int NOT NULL, a int, b text)",
        "CREATE TABLE",
    ),
    ("CREATE UNIQUE INDEX t3_id ON t3 (id)", "CREATE INDEX"),
    ("CREATE TABLE t4 (id int, a int)", "CREATE TABLE"),
    ("CREATE UNIQUE INDEX t4_id ON t4 (id)", "CREATE INDEX"),
    ("CREATE INDEX t4_a ON t4 (a)", "CREATE INDEX"),
    (
        "CREATE UNIQUE INDEX t4_p ON t4 (a) WHERE a > 0",
        "CREATE INDEX",
    ),
    (
        "CREATE TABLE t5 (id int NOT NULL, a int NOT NULL)",
        "CREATE TABLE",
    ),
    ("CREATE UNIQUE INDEX t5_d ON t5 (id) ", "CREATE INDEX"),
    (
        "ALTER TABLE t5 ADD CONSTRAINT t5_def UNIQUE (a) DEFERRABLE",
        "ALTER TABLE",
    ),
    ("INSERT INTO t1 VALUES (1, 1, 'x')", "INSERT 0 1"),
    ("INSERT INTO t2 VALUES (1, 'x')", "INSERT 0 1"),
    ("INSERT INTO t3 VALUES (1, 1, 'x')", "INSERT 0 1"),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname IN ('t1','t2','t3','t4','t5','pg_class','pg_namespace') ORDER BY 1",
        "pg_class|n\npg_namespace|n\nt1|d\nt2|d\nt3|d\nt4|d\nt5|d",
    ),
    ("ALTER TABLE t2 REPLICA IDENTITY FULL", "ALTER TABLE"),
    (
        "ALTER TABLE t3 REPLICA IDENTITY USING INDEX t3_id",
        "ALTER TABLE",
    ),
    ("ALTER TABLE t1 REPLICA IDENTITY NOTHING", "ALTER TABLE"),
    (
        "ALTER TABLE t4 REPLICA IDENTITY USING INDEX t4_id",
        "ERROR:  42809: index \"t4_id\" cannot be used as replica identity because column \"id\" is nullable",
    ),
    (
        "ALTER TABLE t4 REPLICA IDENTITY USING INDEX t4_a",
        "ERROR:  42809: cannot use non-unique index \"t4_a\" as replica identity",
    ),
    (
        "ALTER TABLE t4 REPLICA IDENTITY USING INDEX t4_p",
        "ERROR:  0A000: cannot use partial index \"t4_p\" as replica identity",
    ),
    (
        "ALTER TABLE t5 REPLICA IDENTITY USING INDEX t5_def",
        "ERROR:  0A000: cannot use non-immediate index \"t5_def\" as replica identity",
    ),
    (
        "ALTER TABLE t5 REPLICA IDENTITY USING INDEX nosuch",
        "ERROR:  42704: index \"nosuch\" for table \"t5\" does not exist",
    ),
    (
        "ALTER TABLE t5 REPLICA IDENTITY USING INDEX t3_id",
        "ERROR:  42809: \"t3_id\" is not an index for table \"t5\"",
    ),
    (
        "ALTER TABLE t5 REPLICA IDENTITY USING INDEX t5_d",
        "ALTER TABLE",
    ),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname IN ('t1','t2','t3','t4','t5') ORDER BY 1",
        "t1|n\nt2|f\nt3|i\nt4|d\nt5|i",
    ),
    (
        "SELECT c.relname, i.indisreplident FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname IN ('t1_pkey','t3_id','t5_d','t4_id') ORDER BY 1",
        "t1_pkey|f\nt3_id|t\nt4_id|f\nt5_d|t",
    ),
    ("ALTER TABLE t5 REPLICA IDENTITY DEFAULT", "ALTER TABLE"),
    (
        "SELECT c.relname, i.indisreplident FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname IN ('t5_d') ORDER BY 1",
        "t5_d|f",
    ),
    (
        "ALTER TABLE t3 ALTER COLUMN id DROP NOT NULL",
        "ERROR:  42P16: column \"id\" is in index used as replica identity",
    ),
    ("DROP INDEX t3_id", "DROP INDEX"),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname = 't3'",
        "t3|i",
    ),
    ("ALTER TABLE t1 REPLICA IDENTITY DEFAULT", "ALTER TABLE"),
    (
        "CREATE TABLE t6 (id int PRIMARY KEY, a int, b text)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE t7 (a int, b text)", "CREATE TABLE"),
    ("CREATE TABLE t8 (a int, b text)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION p1 FOR TABLE t6, t7",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION p2 FOR TABLE t8 WITH (publish = 'insert')",
        "CREATE PUBLICATION",
    ),
    ("INSERT INTO t6 VALUES (1, 1, 'x')", "INSERT 0 1"),
    ("INSERT INTO t7 VALUES (1, 'x')", "INSERT 0 1"),
    ("INSERT INTO t8 VALUES (1, 'x')", "INSERT 0 1"),
    ("UPDATE t6 SET a = 2", "UPDATE 1"),
    (
        "UPDATE t7 SET a = 2",
        "ERROR:  55000: cannot update table \"t7\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "DELETE FROM t7",
        "ERROR:  55000: cannot delete from table \"t7\" because it does not have a replica identity and publishes deletes\nHINT:  To enable deleting from the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("UPDATE t8 SET a = 2", "UPDATE 1"),
    ("DELETE FROM t8", "DELETE 1"),
    (
        "UPDATE t7 SET a = 2 WHERE false",
        "ERROR:  55000: cannot update table \"t7\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "DELETE FROM t7 WHERE a = 99",
        "ERROR:  55000: cannot delete from table \"t7\" because it does not have a replica identity and publishes deletes\nHINT:  To enable deleting from the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("TRUNCATE t7", "TRUNCATE TABLE"),
    ("ALTER TABLE t7 REPLICA IDENTITY FULL", "ALTER TABLE"),
    ("UPDATE t7 SET a = 3", "UPDATE 0"),
    ("ALTER TABLE t6 REPLICA IDENTITY NOTHING", "ALTER TABLE"),
    (
        "UPDATE t6 SET a = 3",
        "ERROR:  55000: cannot update table \"t6\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "INSERT INTO t6 VALUES (2, 2, 'y') ON CONFLICT (id) DO UPDATE SET a = 9",
        "ERROR:  55000: cannot update table \"t6\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "INSERT INTO t6 VALUES (1, 2, 'y') ON CONFLICT (id) DO UPDATE SET a = 9",
        "ERROR:  55000: cannot update table \"t6\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("ALTER TABLE t6 REPLICA IDENTITY DEFAULT", "ALTER TABLE"),
    (
        "CREATE TABLE t9 (id int PRIMARY KEY, a int, b text)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t9 VALUES (1, 1, 'x')", "INSERT 0 1"),
    (
        "CREATE PUBLICATION p3 FOR TABLE t9 WHERE (a > 0)",
        "CREATE PUBLICATION",
    ),
    (
        "UPDATE t9 SET b = 'y'",
        "ERROR:  42P10: cannot update table \"t9\"\nDETAIL:  Column used in the publication WHERE expression is not part of the replica identity.",
    ),
    (
        "DELETE FROM t9",
        "ERROR:  42P10: cannot delete from table \"t9\"\nDETAIL:  Column used in the publication WHERE expression is not part of the replica identity.",
    ),
    (
        "CREATE TABLE t10 (id int PRIMARY KEY, a int, b text)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t10 VALUES (1, 1, 'x')", "INSERT 0 1"),
    (
        "CREATE PUBLICATION p4 FOR TABLE t10 (id, a)",
        "CREATE PUBLICATION",
    ),
    ("UPDATE t10 SET b = 'y'", "UPDATE 1"),
    (
        "CREATE TABLE t11 (id int PRIMARY KEY, a int, b text)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t11 VALUES (1, 1, 'x')", "INSERT 0 1"),
    (
        "CREATE PUBLICATION p5 FOR TABLE t11 (a, b)",
        "CREATE PUBLICATION",
    ),
    (
        "UPDATE t11 SET b = 'y'",
        "ERROR:  42P10: cannot update table \"t11\"\nDETAIL:  Column list used by the publication does not cover the replica identity.",
    ),
    (
        "DELETE FROM t11",
        "ERROR:  42P10: cannot delete from table \"t11\"\nDETAIL:  Column list used by the publication does not cover the replica identity.",
    ),
    (
        "CREATE TABLE t12 (id int PRIMARY KEY, a int)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t12 VALUES (1, 1)", "INSERT 0 1"),
    (
        "CREATE PUBLICATION p6 FOR TABLE t12 WHERE (id > 0)",
        "CREATE PUBLICATION",
    ),
    ("UPDATE t12 SET a = 2", "UPDATE 1"),
    (
        "CREATE PUBLICATION pall FOR ALL TABLES",
        "CREATE PUBLICATION",
    ),
    ("CREATE TABLE t13 (a int)", "CREATE TABLE"),
    ("INSERT INTO t13 VALUES (1)", "INSERT 0 1"),
    (
        "UPDATE t13 SET a = 2",
        "ERROR:  55000: cannot update table \"t13\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("DROP PUBLICATION pall", "DROP PUBLICATION"),
    ("UPDATE t13 SET a = 2", "UPDATE 1"),
    ("CREATE SCHEMA s", "CREATE SCHEMA"),
    ("CREATE TABLE s.t14 (a int)", "CREATE TABLE"),
    ("INSERT INTO s.t14 VALUES (1)", "INSERT 0 1"),
    (
        "CREATE PUBLICATION ps FOR TABLES IN SCHEMA s",
        "CREATE PUBLICATION",
    ),
    (
        "UPDATE s.t14 SET a = 2",
        "ERROR:  55000: cannot update table \"t14\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "DELETE FROM s.t14",
        "ERROR:  55000: cannot delete from table \"t14\" because it does not have a replica identity and publishes deletes\nHINT:  To enable deleting from the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("CREATE TABLE t15 (id int NOT NULL)", "CREATE TABLE"),
    (
        "CREATE UNIQUE INDEX t15_e ON t15 ((id + 1))",
        "CREATE INDEX",
    ),
    (
        "ALTER TABLE t15 REPLICA IDENTITY USING INDEX t15_e",
        "ERROR:  0A000: cannot use expression index \"t15_e\" as replica identity",
    ),
];

const REACH: &[(&str, &str)] = &[
    (
        "CREATE TABLE pt (a int, b int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE",
    ),
    ("INSERT INTO pt VALUES (1, 1), (11, 1)", "INSERT 0 2"),
    ("CREATE PUBLICATION pp FOR TABLE pt", "CREATE PUBLICATION"),
    (
        "UPDATE pt SET b = 2",
        "ERROR:  55000: cannot update table \"pt1\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "UPDATE pt1 SET b = 2",
        "ERROR:  55000: cannot update table \"pt1\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "DELETE FROM pt WHERE a = 1",
        "ERROR:  55000: cannot delete from table \"pt1\" because it does not have a replica identity and publishes deletes\nHINT:  To enable deleting from the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname IN ('pt','pt1','pt2') ORDER BY 1",
        "pt|d\npt1|d\npt2|d",
    ),
    ("ALTER TABLE pt REPLICA IDENTITY FULL", "ALTER TABLE"),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname IN ('pt','pt1','pt2') ORDER BY 1",
        "pt|f\npt1|d\npt2|d",
    ),
    (
        "UPDATE pt SET b = 3",
        "ERROR:  55000: cannot update table \"pt1\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("ALTER TABLE pt1 REPLICA IDENTITY FULL", "ALTER TABLE"),
    ("ALTER TABLE pt2 REPLICA IDENTITY FULL", "ALTER TABLE"),
    ("UPDATE pt SET b = 3", "UPDATE 2"),
    ("CREATE TABLE m (id int, v int)", "CREATE TABLE"),
    ("INSERT INTO m VALUES (1, 1)", "INSERT 0 1"),
    ("CREATE PUBLICATION pm FOR TABLE m", "CREATE PUBLICATION"),
    (
        "MERGE INTO m USING (VALUES (1)) s(id) ON m.id = s.id WHEN MATCHED THEN UPDATE SET v = 2",
        "ERROR:  55000: cannot update table \"m\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "MERGE INTO m USING (VALUES (2)) s(id) ON m.id = s.id WHEN NOT MATCHED THEN INSERT VALUES (2, 2)",
        "MERGE 1",
    ),
    (
        "MERGE INTO m USING (VALUES (1)) s(id) ON m.id = s.id WHEN MATCHED THEN DELETE",
        "ERROR:  55000: cannot delete from table \"m\" because it does not have a replica identity and publishes deletes\nHINT:  To enable deleting from the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("CREATE VIEW mv AS SELECT * FROM m", "CREATE VIEW"),
    (
        "UPDATE mv SET v = 3",
        "ERROR:  55000: cannot update table \"m\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    (
        "WITH u AS (UPDATE m SET v = 4 RETURNING *) SELECT count(*) FROM u",
        "ERROR:  55000: cannot update table \"m\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("CREATE TABLE inh_p (a int)", "CREATE TABLE"),
    (
        "CREATE TABLE inh_c (b int) INHERITS (inh_p)",
        "CREATE TABLE",
    ),
    ("INSERT INTO inh_c VALUES (1, 1)", "INSERT 0 1"),
    (
        "CREATE PUBLICATION pi FOR TABLE ONLY inh_c",
        "CREATE PUBLICATION",
    ),
    (
        "UPDATE inh_p SET a = 2",
        "ERROR:  55000: cannot update table \"inh_c\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("ALTER TABLE m REPLICA IDENTITY FULL", "ALTER TABLE"),
    ("CREATE TABLE ri (id int NOT NULL, v int)", "CREATE TABLE"),
    ("CREATE UNIQUE INDEX ri_id ON ri (id)", "CREATE INDEX"),
    (
        "ALTER TABLE ri REPLICA IDENTITY USING INDEX ri_id",
        "ALTER TABLE",
    ),
    ("ALTER INDEX ri_id RENAME TO ri_id2", "ALTER INDEX"),
    (
        "SELECT c.relname, i.indisreplident FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname LIKE 'ri_id%'",
        "ri_id2|t",
    ),
    ("SELECT pg_get_replica_identity_index('ri')", "ri_id2"),
    ("SELECT pg_get_replica_identity_index('m')", ""),
    ("REINDEX INDEX ri_id2", "REINDEX"),
    (
        "SELECT c.relname, i.indisreplident FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname LIKE 'ri_id%'",
        "ri_id2|t",
    ),
    ("ALTER TABLE ri ALTER COLUMN id TYPE bigint", "ALTER TABLE"),
    (
        "SELECT c.relname, i.indisreplident FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname LIKE 'ri_id%'",
        "ri_id2|t",
    ),
    (
        "SELECT relreplident FROM pg_class WHERE relname = 'ri'",
        "i",
    ),
    ("CREATE TABLE ri2 (LIKE ri INCLUDING ALL)", "CREATE TABLE"),
    (
        "SELECT relreplident FROM pg_class WHERE relname = 'ri2'",
        "d",
    ),
    ("CREATE TEMP TABLE tt (a int)", "CREATE TABLE"),
    ("ALTER TABLE tt REPLICA IDENTITY FULL", "ALTER TABLE"),
    (
        "SELECT relreplident FROM pg_class WHERE relname = 'tt'",
        "f",
    ),
    ("CREATE MATERIALIZED VIEW mat AS SELECT 1 AS x", "SELECT 1"),
    ("ALTER TABLE mat REPLICA IDENTITY FULL", "ALTER TABLE"),
    (
        "ALTER MATERIALIZED VIEW mat REPLICA IDENTITY FULL",
        "ALTER MATERIALIZED VIEW",
    ),
    (
        "SELECT relname, relreplident FROM pg_class WHERE relname IN ('mat','mv') ORDER BY 1",
        "mat|f\nmv|n",
    ),
    ("CREATE SEQUENCE sq", "CREATE SEQUENCE"),
    (
        "SELECT relreplident FROM pg_class WHERE relname = 'sq'",
        "n",
    ),
    (
        "SELECT relreplident FROM pg_class WHERE relname = 'ri_id2'",
        "n",
    ),
    ("CREATE TABLE pk1 (id int PRIMARY KEY)", "CREATE TABLE"),
    ("SELECT pg_get_replica_identity_index('pk1')", "pk1_pkey"),
    ("ALTER TABLE ri_id2 RENAME TO ri_id3", "ALTER TABLE"),
    ("SELECT pg_get_replica_identity_index('ri')", "ri_id3"),
    (
        "CREATE TABLE kp (a int, b int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE kp1 PARTITION OF kp FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE kp2 PARTITION OF kp FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE",
    ),
    ("INSERT INTO kp VALUES (1, 1)", "INSERT 0 1"),
    ("CREATE PUBLICATION pk FOR TABLE kp", "CREATE PUBLICATION"),
    (
        "UPDATE kp SET a = 11",
        "ERROR:  55000: cannot update table \"kp1\" because it does not have a replica identity and publishes updates\nHINT:  To enable updating the table, set REPLICA IDENTITY using ALTER TABLE.",
    ),
    ("SELECT * FROM kp", "1|1"),
];
