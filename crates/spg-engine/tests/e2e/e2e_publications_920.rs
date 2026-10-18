//! 9.2.0 — publications as PostgreSQL 18.6 keeps them: the tables, column
//! lists, row filters and schemas each lists (`pg_publication_rel`,
//! `pg_publication_namespace`, `pg_publication_tables`), its options,
//! `ALTER PUBLICATION … ADD / DROP / SET`, the refusals, and the members
//! following a table or a column renamed, moved or dropped.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, EngineError, QueryResult};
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
            // the layer a message came from, which the server takes off
            let msg = ["parse: ", "corrupt on-disk format: "]
                .iter()
                .fold(msg.as_str(), |m, p| m.strip_prefix(p).unwrap_or(m))
                .to_string();
            format!("ERROR:  {code}: {msg}")
        }
    }
}

fn replay(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        // a command PostgreSQL completed answers with its tag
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
fn members_options_and_alterations_read_as_postgres() {
    replay(PUB2);
    replay(PUB3);
}

#[test]
fn duplicates_schemas_and_alter_refusals_read_as_postgres() {
    replay(PUB4);
}

#[test]
fn options_row_filters_and_relation_kinds_read_as_postgres() {
    replay(PUB5);
}

#[test]
fn members_follow_columns_tables_schemas_and_owners() {
    replay(PUB6);
    replay(PUBREN);
}

#[test]
fn row_filter_nodes_options_and_privileges_read_as_postgres() {
    replay(PUB7);
}

#[test]
fn publication_functions_read_as_postgres() {
    replay(PUBFN);
}

/// Where PostgreSQL draws the caret under a refused row filter: at the
/// node it refuses, not at the filter's start.
#[test]
fn a_refused_row_filter_points_at_the_node() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t1 (a int PRIMARY KEY, b text, c int)")
        .unwrap();
    e.execute("CREATE FUNCTION f(int) RETURNS int IMMUTABLE LANGUAGE sql AS 'SELECT $1'")
        .unwrap();
    for (sql, at) in [
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (c > 1 AND nosuch = 1)",
            "nosuch",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (nosuch > 1)",
            "nosuch",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (count(*) > 1)",
            "count",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (c > 1 AND sum(a) > 1)",
            "sum",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (a > 1 AND now() > '2020-01-01')",
            "now",
        ),
        ("CREATE PUBLICATION x FOR TABLE t1 WHERE (1 < f(a))", "f(a)"),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (c > 1 OR b IN (SELECT 'x'))",
            "b IN",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (c > 1 AND a::text = '1')",
            "a::text",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (b = 1::text)",
            "1::text",
        ),
        ("CREATE PUBLICATION x FOR TABLE t1 WHERE (c + 1)", "c + 1"),
        ("CREATE PUBLICATION x FOR TABLE t1 WHERE (a > $1)", "$1"),
    ] {
        let err = e.execute(sql).unwrap_err();
        let EngineError::Located { at: element, .. } = &err else {
            panic!("{sql}: no position in {err:?}");
        };
        let got =
            spg_sql::element_position::element_position(sql, spg_sql::lexer::Dialect::PG, element);
        assert_eq!(got, sql.find(at).map(|i| i + 1), "{sql}");
    }
}

/// A publication outlives a restart, with its members and options.
#[test]
fn publications_come_back_from_a_snapshot() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA ps",
        "CREATE TABLE t1 (a int PRIMARY KEY, b text)",
        "CREATE PUBLICATION p FOR TABLE t1 (a) WHERE (a > 5) \
         WITH (publish = 'insert', publish_via_partition_root)",
        "ALTER PUBLICATION p SET (publish = 'insert')",
        "CREATE PUBLICATION q FOR TABLES IN SCHEMA ps",
    ] {
        e.execute(sql).unwrap();
    }
    let ask = "SELECT p.oid, pubinsert, pubupdate, pubviaroot, r.oid, \
               pg_get_expr(r.prqual, r.prrelid), r.prattrs::text, \
               (SELECT pn.oid FROM pg_publication_namespace pn JOIN pg_publication q \
                ON q.oid = pn.pnpubid WHERE q.pubname = 'q') \
               FROM pg_publication p JOIN pg_publication_rel r ON r.prpubid = p.oid";
    let before = run(&mut e, ask);
    assert!(
        before.contains("|t|f|t|") && before.contains("|(a > 5)|1|"),
        "{before}"
    );
    let mut back = Engine::restore_envelope(&e.snapshot()).unwrap();
    assert_eq!(run(&mut back, ask), before);
}

/// PostgreSQL warns that a publication is not decoded where the server
/// does not log for logical decoding.
#[test]
fn creating_a_publication_warns_about_wal_level() {
    let mut e = Engine::new();
    e.execute("CREATE PUBLICATION p").unwrap();
    let notes = e.take_notices();
    let [n] = notes.as_slice() else {
        panic!("{notes:?}");
    };
    assert_eq!(
        spg_engine::sqlstate::notice_sqlstate(n.severity, &n.message),
        "55000"
    );
    assert_eq!(
        n.message,
        "\"wal_level\" is insufficient to publish logical changes\n\
         HINT:  Set \"wal_level\" to \"logical\" before creating subscriptions."
    );
}

const PUB2: &[(&str, &str)] = &[
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE t2 (a int)", "CREATE TABLE"),
    ("CREATE TABLE ps.t3 (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION p1 FOR TABLE t1, t2",
        "CREATE PUBLICATION",
    ),
    ("CREATE PUBLICATION p2 FOR ALL TABLES", "CREATE PUBLICATION"),
    (
        "CREATE PUBLICATION p3 FOR TABLES IN SCHEMA ps",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION p4 FOR TABLE t1 (a) WHERE (a > 5)",
        "CREATE PUBLICATION",
    ),
    ("CREATE PUBLICATION p5", "CREATE PUBLICATION"),
    (
        "SELECT pubname, puballtables, pubinsert, pubupdate, pubdelete, pubtruncate, pubviaroot FROM pg_publication ORDER BY 1",
        "p1|f|t|t|t|t|f\np2|t|t|t|t|t|f\np3|f|t|t|t|t|f\np4|f|t|t|t|t|f\np5|f|t|t|t|t|f",
    ),
    (
        "SELECT p.pubname, r.prrelid::regclass, pg_get_expr(r.prqual, r.prrelid), r.prattrs::text FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid ORDER BY 1, 2",
        "p1|t1||\np1|t2||\np4|t1|(a > 5)|1",
    ),
    (
        "SELECT p.pubname, n.nspname FROM pg_publication_namespace pn JOIN pg_publication p ON p.oid = pn.pnpubid JOIN pg_namespace n ON n.oid = pn.pnnspid",
        "p3|ps",
    ),
    (
        "SELECT pubname, schemaname, tablename, attnames, rowfilter FROM pg_publication_tables ORDER BY 1, 2, 3",
        "p1|public|t1|{a,b}|\np1|public|t2|{a}|\np2|ps|t3|{a}|\np2|public|t1|{a,b}|\np2|public|t2|{a}|\np3|ps|t3|{a}|\np4|public|t1|{a}|(a > 5)",
    ),
    ("ALTER PUBLICATION p5 ADD TABLE t2", "ALTER PUBLICATION"),
    ("ALTER PUBLICATION p1 DROP TABLE t2", "ALTER PUBLICATION"),
    ("ALTER PUBLICATION p3 ADD TABLE t1", "ALTER PUBLICATION"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname IN ('p1','p3','p5') ORDER BY 1, 2, 3",
        "p1|public|t1\np3|ps|t3\np3|public|t1\np5|public|t2",
    ),
    ("ALTER PUBLICATION p1 SET TABLE t2", "ALTER PUBLICATION"),
    (
        "SELECT pubname, tablename FROM pg_publication_tables WHERE pubname = 'p1'",
        "p1|t2",
    ),
    (
        "ALTER PUBLICATION p1 ADD TABLE t2",
        "ERROR:  42710: relation \"t2\" is already member of publication \"p1\"",
    ),
    (
        "ALTER PUBLICATION p1 ADD TABLE nosuch",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "ALTER PUBLICATION p1 DROP TABLE t1",
        "ERROR:  42704: relation \"t1\" is not part of the publication",
    ),
    ("DROP TABLE t2", "DROP TABLE"),
    (
        "SELECT pubname, tablename FROM pg_publication_tables WHERE pubname IN ('p1','p5') ORDER BY 1",
        "",
    ),
    (
        "ALTER PUBLICATION p2 ADD TABLE t1",
        "ERROR:  55000: publication \"p2\" is defined as FOR ALL TABLES\nDETAIL:  Tables cannot be added to or dropped from FOR ALL TABLES publications.",
    ),
];

const PUB3: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE ps.t3 (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION q1 FOR TABLE t1 WITH (publish = 'insert, update', publish_via_partition_root = true)",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT pubname, pubinsert, pubupdate, pubdelete, pubtruncate, pubviaroot FROM pg_publication",
        "q1|t|t|f|f|t",
    ),
    (
        "ALTER PUBLICATION q1 SET (publish = 'delete')",
        "ALTER PUBLICATION",
    ),
    (
        "SELECT pubname, pubinsert, pubupdate, pubdelete, pubtruncate FROM pg_publication",
        "q1|f|f|t|f",
    ),
    (
        "CREATE PUBLICATION q2 FOR TABLE t1 (a, nosuch)",
        "ERROR:  42703: column \"nosuch\" of relation \"t1\" does not exist",
    ),
    (
        "CREATE PUBLICATION q3 FOR TABLE t1 WHERE (random() > 0.5)",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION q4 FOR TABLE t1, t1",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION q5 FOR TABLE t1 (c, a) WHERE (b = 'x'), TABLES IN SCHEMA ps",
        "ERROR:  22023: cannot use column list for relation \"public.t1\" in publication \"q5\"\nDETAIL:  Column lists cannot be specified in publications containing FOR TABLES IN SCHEMA elements.",
    ),
    (
        "SELECT pubname, schemaname, tablename, attnames, rowfilter FROM pg_publication_tables WHERE pubname = 'q5' ORDER BY 2, 3",
        "",
    ),
    ("ALTER TABLE t1 RENAME TO t1r", "ALTER TABLE"),
    (
        "SELECT pubname, tablename FROM pg_publication_tables WHERE pubname IN ('q1','q5') ORDER BY 1, 2",
        "q1|t1r",
    ),
    ("ALTER TABLE ps.t3 SET SCHEMA public", "ALTER TABLE"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'q5' ORDER BY 2, 3",
        "",
    ),
    ("CREATE TABLE ps.t4 (a int)", "CREATE TABLE"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'q5' ORDER BY 2, 3",
        "",
    ),
    ("DROP SCHEMA ps CASCADE", "DROP SCHEMA"),
    (
        "ALTER PUBLICATION q5 DROP TABLES IN SCHEMA ps",
        "ERROR:  42704: publication \"q5\" does not exist",
    ),
    (
        "CREATE PUBLICATION q6 FOR TABLE ONLY t1r",
        "CREATE PUBLICATION",
    ),
    ("CREATE PUBLICATION q7 FOR TABLE t1r*", "CREATE PUBLICATION"),
    (
        "ALTER PUBLICATION q1 ADD TABLE t1r",
        "ERROR:  42710: relation \"t1r\" is already member of publication \"q1\"",
    ),
    ("ALTER PUBLICATION q1 RENAME TO q1x", "ALTER PUBLICATION"),
    (
        "SELECT pubname FROM pg_publication ORDER BY 1",
        "q1x\nq4\nq6\nq7",
    ),
];

const PUB4: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE t2 (a int)", "CREATE TABLE"),
    ("CREATE TABLE ps.t3 (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION r1 FOR TABLE t1 (c, a) WHERE (b = 'x' AND c > 1)",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT p.pubname, r.prrelid::regclass, pg_get_expr(r.prqual, r.prrelid), r.prattrs::text FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid ORDER BY 1, 2",
        "r1|t1|((b = 'x'::text) AND (c > 1))|1 3",
    ),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables WHERE pubname = 'r1'",
        "r1|{a,c}|((b = 'x'::text) AND (c > 1))",
    ),
    (
        "CREATE PUBLICATION r2 FOR TABLES IN SCHEMA ps, TABLE t2",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1, t1 WHERE (a > 1)",
        "ERROR:  42710: conflicting or redundant WHERE clauses for table \"t1\"",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (a > 1), t1",
        "ERROR:  42710: conflicting or redundant WHERE clauses for table \"t1\"",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 (a), t1 (b)",
        "ERROR:  42710: conflicting or redundant column lists for table \"t1\"",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLES IN SCHEMA ps, ps",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLES IN SCHEMA nosuch",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (publish = 'foo')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (bogus = 1)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (publish = 'insert', publish = 'update')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (publish_via_partition_root)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (publish = '')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WITH (publish = ' Insert , truncate ')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "SELECT pubname, pubinsert, pubupdate, pubdelete, pubtruncate, pubviaroot FROM pg_publication WHERE pubname = 'r3'",
        "r3|t|t|t|t|f",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (nosuch > 1)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (count(*) > 1)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (a IN (SELECT 1))",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE FUNCTION f(int) RETURNS int IMMUTABLE LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (f(a) > 1)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (now() > '2020-01-01')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (lower(b) = 'x')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 WHERE (a)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 (a, a)",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "CREATE PUBLICATION r3 FOR TABLE t1 ()",
        "ERROR:  42601: syntax error at or near \")\"",
    ),
    (
        "CREATE PUBLICATION r3 FOR ALL TABLES WITH (publish = 'insert')",
        "ERROR:  42710: publication \"r3\" already exists",
    ),
    (
        "ALTER PUBLICATION r3 SET (publish = 'update')",
        "ALTER PUBLICATION",
    ),
    (
        "ALTER PUBLICATION r3 ADD TABLES IN SCHEMA ps",
        "ERROR:  42710: schema \"ps\" is already member of publication \"r3\"",
    ),
    ("CREATE PUBLICATION r4", "CREATE PUBLICATION"),
    (
        "ALTER PUBLICATION r4 ADD TABLES IN SCHEMA ps",
        "ALTER PUBLICATION",
    ),
    (
        "ALTER PUBLICATION r4 ADD TABLES IN SCHEMA ps",
        "ERROR:  42710: schema \"ps\" is already member of publication \"r4\"",
    ),
    (
        "ALTER PUBLICATION r4 DROP TABLES IN SCHEMA public",
        "ERROR:  42704: tables from schema \"public\" are not part of the publication",
    ),
    ("ALTER PUBLICATION r4 ADD TABLE ps.t3", "ALTER PUBLICATION"),
    (
        "ALTER PUBLICATION r4 ADD TABLE t1 (a)",
        "ERROR:  22023: cannot use column list for relation \"public.t1\" in publication \"r4\"\nDETAIL:  Column lists cannot be specified in publications containing FOR TABLES IN SCHEMA elements.",
    ),
    (
        "ALTER PUBLICATION r4 SET TABLES IN SCHEMA public, TABLE t2",
        "ALTER PUBLICATION",
    ),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'r4' ORDER BY 2, 3",
        "r4|public|t1\nr4|public|t2",
    ),
    (
        "ALTER PUBLICATION r4 SET TABLE t1 WHERE (a > 2)",
        "ALTER PUBLICATION",
    ),
    (
        "SELECT pubname, schemaname, tablename, rowfilter FROM pg_publication_tables WHERE pubname = 'r4' ORDER BY 2, 3",
        "r4|public|t1|(a > 2)",
    ),
    (
        "SELECT count(*) FROM pg_publication_namespace pn JOIN pg_publication p ON p.oid = pn.pnpubid WHERE pubname = 'r4'",
        "0",
    ),
    (
        "ALTER PUBLICATION r4 DROP TABLE t1 WHERE (a > 2)",
        "ERROR:  42601: cannot use a WHERE clause when removing a table from a publication",
    ),
    (
        "ALTER PUBLICATION r4 DROP TABLE t1 (a)",
        "ERROR:  42601: column list must not be specified in ALTER PUBLICATION ... DROP",
    ),
    (
        "ALTER PUBLICATION r4 DROP TABLE IF EXISTS nosuch",
        "ERROR:  42601: syntax error at or near \"EXISTS\"",
    ),
    (
        "ALTER PUBLICATION r4 DROP TABLE t1, t1",
        "ALTER PUBLICATION",
    ),
    ("ALTER PUBLICATION r4 SET TABLE t1, t2", "ALTER PUBLICATION"),
    (
        "ALTER PUBLICATION r4 DROP TABLE t1, t1",
        "ALTER PUBLICATION",
    ),
    (
        "SELECT tablename FROM pg_publication_tables WHERE pubname = 'r4'",
        "t2",
    ),
    (
        "ALTER PUBLICATION nosuch ADD TABLE t1",
        "ERROR:  42704: publication \"nosuch\" does not exist",
    ),
    (
        "ALTER PUBLICATION r4 ADD TABLE t2, TABLES IN SCHEMA ps",
        "ERROR:  42710: relation \"t2\" is already member of publication \"r4\"",
    ),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'r4' ORDER BY 2, 3",
        "r4|public|t2",
    ),
    ("CREATE TABLE ps.t5 (a int)", "CREATE TABLE"),
    ("ALTER TABLE t2 SET SCHEMA ps", "ALTER TABLE"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'r4' ORDER BY 2, 3",
        "r4|ps|t2",
    ),
    (
        "SELECT p.pubname, r.prrelid::regclass FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid WHERE pubname = 'r4'",
        "r4|ps.t2",
    ),
    (
        "ALTER TABLE t1 DROP COLUMN c",
        "ERROR:  2BP01: cannot drop column c of table t1 because other objects depend on it\nDETAIL:  publication of table t1 in publication r1 depends on column c of table t1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("ALTER TABLE t1 RENAME COLUMN c TO cc", "ALTER TABLE"),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables WHERE pubname = 'r1'",
        "r1|{a,cc}|((b = 'x'::text) AND (cc > 1))",
    ),
    ("INSERT INTO ps.t2 VALUES (1)", "INSERT 0 1"),
    ("DROP SCHEMA ps CASCADE", "DROP SCHEMA"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables ORDER BY 1, 2, 3",
        "r1|public|t1",
    ),
];

const PUB5: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE t2 (a int)", "CREATE TABLE"),
    ("CREATE TABLE ps.t3 (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION e0 FOR TABLE t1, t1 WHERE (a > 1)",
        "ERROR:  42710: conflicting or redundant WHERE clauses for table \"t1\"",
    ),
    (
        "CREATE PUBLICATION e1 FOR TABLE t1 (a), t1 (b)",
        "ERROR:  42710: conflicting or redundant column lists for table \"t1\"",
    ),
    (
        "CREATE PUBLICATION e2 FOR TABLES IN SCHEMA nosuch",
        "ERROR:  3F000: schema \"nosuch\" does not exist",
    ),
    (
        "CREATE PUBLICATION e3 FOR TABLE t1 WITH (publish = 'foo')",
        "ERROR:  42601: unrecognized value for publication option \"publish\": \"foo\"",
    ),
    (
        "CREATE PUBLICATION e4 FOR TABLE t1 WITH (bogus = 1)",
        "ERROR:  42601: unrecognized publication parameter: \"bogus\"",
    ),
    (
        "CREATE PUBLICATION e5 FOR TABLE t1 WITH (publish = 'insert', publish = 'update')",
        "ERROR:  42601: conflicting or redundant options",
    ),
    (
        "CREATE PUBLICATION e6 FOR TABLE t1 WITH (publish_via_partition_root)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e7 FOR TABLE t1 WITH (publish = '')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e8 FOR TABLE t1 WITH (publish = ' Insert , truncate ')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e9 FOR TABLE t1 WITH (publish_via_partition_root = 'yes', publish = insert)",
        "ERROR:  42601: publish_via_partition_root requires a Boolean value",
    ),
    (
        "CREATE PUBLICATION e10 FOR TABLE t1 WITH (publish_via_partition_root = 'maybe')",
        "ERROR:  42601: publish_via_partition_root requires a Boolean value",
    ),
    (
        "SELECT pubname, pubinsert, pubupdate, pubdelete, pubtruncate, pubviaroot FROM pg_publication ORDER BY 1",
        "e6|t|t|t|t|t\ne7|f|f|f|f|f\ne8|t|f|f|t|f",
    ),
    (
        "CREATE PUBLICATION e11 FOR TABLE t1 WHERE (nosuch > 1)",
        "ERROR:  42703: column \"nosuch\" does not exist",
    ),
    (
        "CREATE PUBLICATION e12 FOR TABLE t1 WHERE (count(*) > 1)",
        "ERROR:  42803: aggregate functions are not allowed in WHERE",
    ),
    (
        "CREATE PUBLICATION e13 FOR TABLE t1 WHERE (a IN (SELECT 1))",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE FUNCTION f(int) RETURNS int IMMUTABLE LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION",
    ),
    (
        "CREATE PUBLICATION e14 FOR TABLE t1 WHERE (f(a) > 1)",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION e15 FOR TABLE t1 WHERE (now() > '2020-01-01')",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION e16 FOR TABLE t1 WHERE (lower(b) = 'x')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e17 FOR TABLE t1 WHERE (a)",
        "ERROR:  42804: argument of PUBLICATION WHERE must be type boolean, not type integer",
    ),
    (
        "CREATE PUBLICATION e18 FOR TABLE t1 (a, a)",
        "ERROR:  42710: duplicate column \"a\" in publication column list",
    ),
    (
        "CREATE PUBLICATION e19 FOR TABLE t1 WHERE (b || 'x' = 'yx')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e20 FOR TABLE t1 WHERE (a::text = '1')",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE PUBLICATION e21 FOR TABLE t1 WHERE (b IS NULL OR a BETWEEN 1 AND 3)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e22 FOR TABLE t1 WHERE (b LIKE 'x%')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e23 FOR TABLE t1 WHERE (a = ANY ('{1,2}'))",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e24 FOR TABLE t1 WHERE (CASE WHEN a > 1 THEN true ELSE false END)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e25 FOR TABLE t1 WHERE (t1.a > 1)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e26 FOR TABLE t1 (ctid)",
        "ERROR:  42P10: cannot use system column \"ctid\" in publication column list",
    ),
    (
        "CREATE PUBLICATION e27 FOR TABLE t1 WHERE (ctid = '(0,1)')",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  System columns are not allowed.",
    ),
    (
        "CREATE PUBLICATION e28 FOR TABLE ps.t3, TABLES IN SCHEMA ps",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e29 FOR TABLE t1 WHERE (a > 1), TABLES IN SCHEMA public",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e30 FOR TABLES IN SCHEMA CURRENT_SCHEMA",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e31 FOR TABLE pg_class",
        "ERROR:  22023: cannot add relation \"pg_class\" to publication\nDETAIL:  This operation is not supported for system tables.",
    ),
    ("CREATE VIEW v AS SELECT 1 AS x", "CREATE VIEW"),
    (
        "CREATE PUBLICATION e32 FOR TABLE v",
        "ERROR:  22023: cannot add relation \"v\" to publication\nDETAIL:  This operation is not supported for views.",
    ),
    ("CREATE TEMP TABLE tt (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION e33 FOR TABLE tt",
        "ERROR:  22023: cannot add relation \"tt\" to publication\nDETAIL:  This operation is not supported for temporary tables.",
    ),
    ("CREATE UNLOGGED TABLE ut (a int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION e34 FOR TABLE ut",
        "ERROR:  22023: cannot add relation \"ut\" to publication\nDETAIL:  This operation is not supported for unlogged tables.",
    ),
    (
        "CREATE PUBLICATION e35 FOR TABLES IN SCHEMA pg_catalog",
        "ERROR:  22023: cannot add schema \"pg_catalog\" to publication\nDETAIL:  This operation is not supported for system schemas.",
    ),
    (
        "CREATE PUBLICATION e36 FOR TABLE t1 WHERE (a > 1) WITH (publish = 'insert')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e37 FOR TABLE t1 WHERE (a > $1)",
        "ERROR:  42P02: there is no parameter $1",
    ),
    (
        "CREATE PUBLICATION e38 FOR TABLE t1 WHERE (a > 1::bigint)",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT p.pubname, pg_get_expr(r.prqual, r.prrelid), r.prattrs::text FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid ORDER BY 1",
        "e16|(lower(b) = 'x'::text)|\ne19|((b || 'x'::text) = 'yx'::text)|\ne21|((b IS NULL) OR ((a >= 1) AND (a <= 3)))|\ne22|(b ~~ 'x%'::text)|\ne23|(a = ANY ('{1,2}'::integer[]))|\ne24|\nCASE\n    WHEN (a > 1) THEN true\n    ELSE false\nEND|\ne25|(a > 1)|\ne28||\ne29|(a > 1)|\ne36|(a > 1)|\ne38|(a > (1)::bigint)|\ne6||\ne7||\ne8||",
    ),
    (
        "SELECT p.pubname, n.nspname FROM pg_publication_namespace pn JOIN pg_publication p ON p.oid = pn.pnpubid JOIN pg_namespace n ON n.oid = pn.pnnspid ORDER BY 1",
        "e28|ps\ne29|public\ne30|public",
    ),
    (
        "SELECT pubname, schemaname, tablename, attnames, rowfilter FROM pg_publication_tables ORDER BY 1, 2, 3",
        "e16|public|t1|{a,b,c}|(lower(b) = 'x'::text)\ne19|public|t1|{a,b,c}|((b || 'x'::text) = 'yx'::text)\ne21|public|t1|{a,b,c}|((b IS NULL) OR ((a >= 1) AND (a <= 3)))\ne22|public|t1|{a,b,c}|(b ~~ 'x%'::text)\ne23|public|t1|{a,b,c}|(a = ANY ('{1,2}'::integer[]))\ne24|public|t1|{a,b,c}|\nCASE\n    WHEN (a > 1) THEN true\n    ELSE false\nEND\ne25|public|t1|{a,b,c}|(a > 1)\ne28|ps|t3|{a}|\ne29|public|t1|{a,b,c}|\ne29|public|t2|{a}|\ne30|public|t1|{a,b,c}|\ne30|public|t2|{a}|\ne36|public|t1|{a,b,c}|(a > 1)\ne38|public|t1|{a,b,c}|(a > (1)::bigint)\ne6|public|t1|{a,b,c}|\ne7|public|t1|{a,b,c}|\ne8|public|t1|{a,b,c}|",
    ),
    (
        "ALTER PUBLICATION e36 SET (publish_via_partition_root)",
        "ALTER PUBLICATION",
    ),
    (
        "ALTER PUBLICATION e36 SET (bogus)",
        "ERROR:  42601: unrecognized publication parameter: \"bogus\"",
    ),
    (
        "ALTER PUBLICATION e36 SET (publish = 'insert'), ADD TABLE t2",
        "ERROR:  42601: syntax error at or near \",\"",
    ),
    (
        "ALTER PUBLICATION e36 ADD TABLE t2 WITH (publish = 'insert')",
        "ERROR:  42601: syntax error at or near \"WITH\"",
    ),
    (
        "ALTER PUBLICATION e36 ADD TABLES IN SCHEMA ps",
        "ALTER PUBLICATION",
    ),
    (
        "ALTER PUBLICATION e36 DROP TABLES IN SCHEMA ps",
        "ALTER PUBLICATION",
    ),
    (
        "ALTER PUBLICATION e36 DROP TABLES IN SCHEMA ps",
        "ERROR:  42704: tables from schema \"ps\" are not part of the publication",
    ),
    (
        "ALTER PUBLICATION e36 DROP TABLES IN SCHEMA nosuch",
        "ERROR:  3F000: schema \"nosuch\" does not exist",
    ),
    (
        "ALTER PUBLICATION e36 ADD TABLES IN SCHEMA nosuch",
        "ERROR:  3F000: schema \"nosuch\" does not exist",
    ),
    (
        "ALTER PUBLICATION e36 DROP TABLE nosuch",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "ALTER PUBLICATION e36 DROP TABLE t2",
        "ERROR:  42704: relation \"t2\" is not part of the publication",
    ),
    (
        "ALTER PUBLICATION e36 SET TABLE t1 (a), t1",
        "ERROR:  42710: conflicting or redundant column lists for table \"t1\"",
    ),
    (
        "ALTER PUBLICATION e36 ADD TABLE t1 WHERE (a > 1)",
        "ERROR:  42710: relation \"t1\" is already member of publication \"e36\"",
    ),
];

const PUB6: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int, d int)",
        "CREATE TABLE",
    ),
    (
        "CREATE PUBLICATION s1 FOR TABLES IN SCHEMA ps",
        "CREATE PUBLICATION",
    ),
    ("DROP SCHEMA ps", "DROP SCHEMA"),
    (
        "ALTER SCHEMA ps RENAME TO ps2",
        "ERROR:  3F000: schema \"ps\" does not exist",
    ),
    (
        "SELECT p.pubname, n.nspname FROM pg_publication_namespace pn JOIN pg_publication p ON p.oid = pn.pnpubid JOIN pg_namespace n ON n.oid = pn.pnnspid",
        "",
    ),
    (
        "CREATE PUBLICATION s2 FOR TABLE t1 (a, c) WHERE (d > 0)",
        "CREATE PUBLICATION",
    ),
    (
        "ALTER TABLE t1 DROP COLUMN d",
        "ERROR:  2BP01: cannot drop column d of table t1 because other objects depend on it\nDETAIL:  publication of table t1 in publication s2 depends on column d of table t1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "ALTER TABLE t1 ALTER COLUMN d TYPE bigint",
        "ERROR:  0A000: cannot alter type of a column used by a publication WHERE clause\nDETAIL:  publication of table t1 in publication s2 depends on column \"d\"",
    ),
    (
        "ALTER TABLE t1 ALTER COLUMN c TYPE bigint",
        "ERROR:  0A000: cannot alter type of a column used by a publication WHERE clause\nDETAIL:  publication of table t1 in publication s2 depends on column \"c\"",
    ),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables WHERE pubname = 's2'",
        "s2|{a,c}|(d > 0)",
    ),
    ("ALTER TABLE t1 DROP COLUMN b", "ALTER TABLE"),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables WHERE pubname = 's2'",
        "s2|{a,c}|(d > 0)",
    ),
    ("SELECT r.prattrs::text FROM pg_publication_rel r", "1 3"),
    ("ALTER TABLE t1 DROP COLUMN c CASCADE", "ALTER TABLE"),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables",
        "",
    ),
    ("SELECT count(*) FROM pg_publication_rel", "0"),
    (
        "CREATE PUBLICATION s3 FOR TABLE t1 WHERE (d > 0)",
        "CREATE PUBLICATION",
    ),
    ("ALTER TABLE t1 DROP COLUMN d CASCADE", "ALTER TABLE"),
    ("SELECT count(*) FROM pg_publication_rel", "0"),
    (
        "SELECT pubname FROM pg_publication ORDER BY 1",
        "s1\ns2\ns3",
    ),
    ("CREATE TABLE t9 (a int)", "CREATE TABLE"),
    ("CREATE PUBLICATION s4 FOR TABLE t9", "CREATE PUBLICATION"),
    (
        "CREATE PUBLICATION s5 FOR TABLE t9 (a)",
        "CREATE PUBLICATION",
    ),
    ("DROP TABLE t9", "DROP TABLE"),
    ("SELECT count(*) FROM pg_publication_rel", "0"),
    ("CREATE ROLE r1 SUPERUSER", "CREATE ROLE"),
    ("SET ROLE r1", "SET"),
    ("CREATE PUBLICATION s6", "CREATE PUBLICATION"),
    ("RESET ROLE", "RESET"),
    ("DROP OWNED BY r1", "DROP OWNED"),
    (
        "SELECT pubname FROM pg_publication ORDER BY 1",
        "s1\ns2\ns3\ns4\ns5",
    ),
    (
        "DROP SCHEMA ps2 CASCADE",
        "ERROR:  3F000: schema \"ps2\" does not exist",
    ),
    (
        "SELECT pubname FROM pg_publication ORDER BY 1",
        "s1\ns2\ns3\ns4\ns5",
    ),
    ("SELECT count(*) FROM pg_publication_namespace", "0"),
    ("CREATE SCHEMA px", "CREATE SCHEMA"),
    ("CREATE TABLE px.z (a int)", "CREATE TABLE"),
    ("CREATE PUBLICATION s7 FOR TABLE px.z", "CREATE PUBLICATION"),
    ("ALTER TABLE px.z RENAME TO z2", "ALTER TABLE"),
    ("DROP SCHEMA px CASCADE", "DROP SCHEMA"),
    ("SELECT count(*) FROM pg_publication_rel", "0"),
    ("CREATE TABLE \"Mixed\" (a int)", "CREATE TABLE"),
    ("SET search_path = ''", "SET"),
    (
        "CREATE PUBLICATION e1 FOR TABLE ONLY public.\"Mixed\", public.t1 WITH (publish = 'insert')",
        "CREATE PUBLICATION",
    ),
    (
        "ALTER PUBLICATION e1 ADD TABLE ONLY public.t5",
        "ERROR:  42P01: relation \"public.t5\" does not exist",
    ),
    (
        "ALTER PUBLICATION e1 DROP TABLE public.\"Mixed\"",
        "ALTER PUBLICATION",
    ),
    (
        "CREATE PUBLICATION e2 FOR TABLE t1",
        "ERROR:  42P01: relation \"t1\" does not exist",
    ),
    ("RESET search_path", "RESET"),
    (
        "SELECT pubname, schemaname, tablename FROM pg_publication_tables WHERE pubname = 'e1' ORDER BY 3",
        "e1|public|t1",
    ),
];

const PUB7: &[(&str, &str)] = &[
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int, d int GENERATED ALWAYS AS (a * 2) STORED)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE ps.t3 (a int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION f(int) RETURNS int IMMUTABLE LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION",
    ),
    (
        "CREATE PUBLICATION x1 FOR TABLE t1 WHERE (a > 1 AND now() > '2020-01-01')",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION x2 FOR TABLE t1 WHERE (1 < f(a))",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION x3 FOR TABLE t1 WHERE (c > 1 OR b IN (SELECT 'x'))",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE PUBLICATION x4 FOR TABLE t1 WHERE (c > 1 AND a::text = '1')",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE PUBLICATION x5 FOR TABLE t1 WHERE (c > 1 AND sum(a) > 1)",
        "ERROR:  42803: aggregate functions are not allowed in WHERE",
    ),
    (
        "CREATE PUBLICATION x6 FOR TABLE t1 WHERE (c > 1 AND nosuch = 1)",
        "ERROR:  42703: column \"nosuch\" does not exist",
    ),
    (
        "CREATE PUBLICATION x7 FOR TABLE t1 WHERE (c + 1)",
        "ERROR:  42804: argument of PUBLICATION WHERE must be type boolean, not type integer",
    ),
    (
        "CREATE PUBLICATION x8 FOR TABLE t1 WHERE (a::bigint > 1 AND b::varchar = 'x' AND c::numeric > 1 AND b = 1::text)",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE PUBLICATION x9 FOR TABLE t1 WHERE (random() > 0.5 AND a > 1)",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  User-defined or built-in mutable functions are not allowed.",
    ),
    (
        "CREATE PUBLICATION x10 FOR TABLE t1 WHERE (b COLLATE \"C\" = 'x')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x11 FOR TABLE t1 WHERE (a IS DISTINCT FROM 1 AND b IS NOT NULL AND NOT (c = 1) AND coalesce(c, 0) = 0 AND nullif(c, 1) IS NULL AND greatest(a, c) > 1)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x12 FOR TABLE t1 WHERE (d > 1)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x13 FOR TABLE t1 (a, d)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x15 FOR TABLE t1 WHERE (b ~ 'x' AND length(b) > 1 AND upper(b) = 'X' AND abs(c) > 1 AND b::int > 1)",
        "ERROR:  0A000: invalid publication WHERE expression\nDETAIL:  Only columns, constants, built-in operators, built-in data types, built-in collations, and immutable built-in functions are allowed.",
    ),
    (
        "CREATE PUBLICATION x16 FOR TABLE t1 WHERE (a = 1) WITH (publish_generated_columns = stored)",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x17 FOR TABLE t1 WITH (publish_generated_columns = 'bogus')",
        "ERROR:  42601: invalid value for publication parameter \"publish_generated_columns\": \"bogus\"\nDETAIL:  Valid values are \"none\" and \"stored\".",
    ),
    (
        "CREATE PUBLICATION x18 FOR TABLE t1 WITH (publish_generated_columns)",
        "ERROR:  42601: invalid value for publication parameter \"publish_generated_columns\": \"\"\nDETAIL:  Valid values are \"none\" and \"stored\".",
    ),
    (
        "CREATE PUBLICATION x19 FOR TABLE t1 WITH (publish = 'insert,,update')",
        "ERROR:  42601: invalid list syntax in parameter \"publish\"",
    ),
    (
        "CREATE PUBLICATION x20 FOR TABLE t1 WITH (publish = 'INSERT')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x21 FOR TABLE t1 WITH (publish = '\"insert\"')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x22 FOR TABLE t1 WITH (publish_via_partition_root = 1, publish = 'update')",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION x23 FOR TABLE t1 WITH (publish_via_partition_root = off)",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT pubname, pubinsert, pubupdate, pubdelete, pubtruncate, pubviaroot, pubgencols FROM pg_publication ORDER BY 1",
        "x10|t|t|t|t|f|n\nx11|t|t|t|t|f|n\nx12|t|t|t|t|f|n\nx13|t|t|t|t|f|n\nx16|t|t|t|t|f|s\nx20|t|f|f|f|f|n\nx21|t|f|f|f|f|n\nx22|f|t|f|f|t|n\nx23|t|t|t|t|f|n",
    ),
    (
        "SELECT p.pubname, pg_get_expr(r.prqual, r.prrelid), r.prattrs::text FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid ORDER BY 1",
        "x10|((b COLLATE \"C\") = 'x'::text)|\nx11|((a IS DISTINCT FROM 1) AND (b IS NOT NULL) AND (NOT (c = 1)) AND (COALESCE(c, 0) = 0) AND (NULLIF(c, 1) IS NULL) AND (GREATEST(a, c) > 1))|\nx12|(d > 1)|\nx13||1 4\nx16|(a = 1)|\nx20||\nx21||\nx22||\nx23||",
    ),
    (
        "SELECT pubname, attnames, rowfilter FROM pg_publication_tables ORDER BY 1",
        "x10|{a,b,c}|((b COLLATE \"C\") = 'x'::text)\nx11|{a,b,c}|((a IS DISTINCT FROM 1) AND (b IS NOT NULL) AND (NOT (c = 1)) AND (COALESCE(c, 0) = 0) AND (NULLIF(c, 1) IS NULL) AND (GREATEST(a, c) > 1))\nx12|{a,b,c}|(d > 1)\nx13|{a,d}|\nx16|{a,b,c,d}|(a = 1)\nx20|{a,b,c}|\nx21|{a,b,c}|\nx22|{a,b,c}|\nx23|{a,b,c}|",
    ),
    ("CREATE PUBLICATION y1 FOR ALL TABLES", "CREATE PUBLICATION"),
    (
        "ALTER PUBLICATION y1 ADD TABLES IN SCHEMA ps",
        "ERROR:  55000: publication \"y1\" is defined as FOR ALL TABLES\nDETAIL:  Schemas cannot be added to or dropped from FOR ALL TABLES publications.",
    ),
    (
        "ALTER PUBLICATION y1 SET TABLE t1",
        "ERROR:  55000: publication \"y1\" is defined as FOR ALL TABLES\nDETAIL:  Tables cannot be added to or dropped from FOR ALL TABLES publications.",
    ),
    (
        "ALTER PUBLICATION y1 DROP TABLE t1",
        "ERROR:  55000: publication \"y1\" is defined as FOR ALL TABLES\nDETAIL:  Tables cannot be added to or dropped from FOR ALL TABLES publications.",
    ),
    (
        "ALTER PUBLICATION x16 DROP TABLE t1 WHERE (a > 1)",
        "ERROR:  42601: cannot use a WHERE clause when removing a table from a publication",
    ),
    (
        "ALTER PUBLICATION x16 DROP TABLE t1 (a)",
        "ERROR:  42601: column list must not be specified in ALTER PUBLICATION ... DROP",
    ),
    (
        "ALTER PUBLICATION x16 DROP TABLES IN SCHEMA ps, TABLE t1",
        "ERROR:  42704: tables from schema \"ps\" are not part of the publication",
    ),
    (
        "CREATE PUBLICATION y2 FOR TABLES IN SCHEMA information_schema",
        "CREATE PUBLICATION",
    ),
    (
        "CREATE PUBLICATION y3 FOR TABLES IN SCHEMA pg_toast",
        "ERROR:  22023: cannot add schema \"pg_toast\" to publication\nDETAIL:  This operation is not supported for system schemas.",
    ),
    ("CREATE SEQUENCE sq", "CREATE SEQUENCE"),
    (
        "CREATE PUBLICATION y4 FOR TABLE sq",
        "ERROR:  22023: cannot add relation \"sq\" to publication\nDETAIL:  This operation is not supported for sequences.",
    ),
    ("CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x", "SELECT 1"),
    (
        "CREATE PUBLICATION y5 FOR TABLE mv",
        "ERROR:  22023: cannot add relation \"mv\" to publication\nDETAIL:  This operation is not supported for materialized views.",
    ),
    (
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    ("CREATE PUBLICATION y6 FOR TABLE pt", "CREATE PUBLICATION"),
    (
        "CREATE PUBLICATION y7 FOR TABLE pt1, pt",
        "CREATE PUBLICATION",
    ),
    ("CREATE TABLE ih (a int)", "CREATE TABLE"),
    ("CREATE TABLE ihc (b int) INHERITS (ih)", "CREATE TABLE"),
    ("CREATE PUBLICATION y8 FOR TABLE ih", "CREATE PUBLICATION"),
    (
        "CREATE PUBLICATION y9 FOR TABLE ONLY ih",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT p.pubname, r.prrelid::regclass FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid WHERE p.pubname LIKE 'y%' ORDER BY 1, 2",
        "y6|pt\ny7|pt\ny7|pt1\ny8|ih\ny8|ihc\ny9|ih",
    ),
    (
        "SELECT pubname, tablename FROM pg_publication_tables WHERE pubname LIKE 'y%' ORDER BY 1, 2",
        "y1|ih\ny1|ihc\ny1|pt1\ny1|t1\ny1|t3\ny6|pt1\ny7|pt1\ny8|ih\ny8|ihc\ny9|ih",
    ),
    ("SET search_path = ''", "SET"),
    (
        "CREATE PUBLICATION y10 FOR TABLES IN SCHEMA CURRENT_SCHEMA",
        "ERROR:  3F000: no schema has been selected for CURRENT_SCHEMA",
    ),
    ("RESET search_path", "RESET"),
    ("CREATE TABLE t5 (a int, b int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION z1 FOR TABLE t5 (a, b) WHERE (b > 0)",
        "CREATE PUBLICATION",
    ),
    ("ALTER TABLE t5 DROP COLUMN b CASCADE", "ALTER TABLE"),
    ("SHOW wal_level", "replica"),
    ("CREATE ROLE nu LOGIN", "CREATE ROLE"),
    ("GRANT CREATE ON DATABASE postgres TO nu", "GRANT"),
    ("SET ROLE nu", "SET"),
    (
        "CREATE PUBLICATION n1 FOR ALL TABLES",
        "ERROR:  42501: must be superuser to create FOR ALL TABLES publication",
    ),
    (
        "CREATE PUBLICATION n2 FOR TABLES IN SCHEMA ps",
        "ERROR:  42501: must be superuser to create FOR TABLES IN SCHEMA publication",
    ),
    (
        "CREATE PUBLICATION n3 FOR TABLE t1",
        "ERROR:  42501: must be owner of table t1",
    ),
    (
        "CREATE TABLE public.nt (a int)",
        "ERROR:  42501: permission denied for schema public",
    ),
    (
        "CREATE PUBLICATION n4 FOR TABLE nt",
        "ERROR:  42P01: relation \"nt\" does not exist",
    ),
    ("CREATE PUBLICATION n5", "CREATE PUBLICATION"),
    (
        "ALTER PUBLICATION n5 ADD TABLES IN SCHEMA ps",
        "ERROR:  42501: must be superuser to add or set schemas",
    ),
    (
        "ALTER PUBLICATION n5 ADD TABLE t1",
        "ERROR:  42501: must be owner of table t1",
    ),
    (
        "ALTER PUBLICATION n5 ADD TABLE nt",
        "ERROR:  42P01: relation \"nt\" does not exist",
    ),
    (
        "ALTER PUBLICATION x16 ADD TABLE nt",
        "ERROR:  42501: must be owner of publication x16",
    ),
    ("RESET ROLE", "RESET"),
];
const PUBFN: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    (
        "CREATE TABLE t1 (a int PRIMARY KEY, b text, c int)",
        "CREATE TABLE",
    ),
    ("CREATE TEMP TABLE tt (a int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT 1 AS x", "CREATE VIEW"),
    (
        "CREATE PUBLICATION p FOR TABLE t1 (a, c) WHERE (a > 5)",
        "CREATE PUBLICATION",
    ),
    ("CREATE PUBLICATION q FOR TABLE t1", "CREATE PUBLICATION"),
    (
        "SELECT pg_relation_is_publishable(1), pg_relation_is_publishable('pg_class'::regclass), pg_relation_is_publishable('t1'::regclass), pg_relation_is_publishable('tt'::regclass), pg_relation_is_publishable('v'::regclass), pg_relation_is_publishable(999999)",
        "|f|t|f|f|",
    ),
    (
        "SELECT pg_get_publication_tables('pub')",
        "ERROR:  42704: publication \"pub\" does not exist",
    ),
    (
        "SELECT * FROM pg_get_publication_tables('nosuch')",
        "ERROR:  42704: publication \"nosuch\" does not exist",
    ),
    (
        "SELECT p.pubname, g.relid::regclass, g.attrs::text, g.qual IS NOT NULL FROM pg_get_publication_tables('p', 'q') g JOIN pg_publication p ON p.oid = g.pubid ORDER BY 1",
        "p|t1|1 3|t\nq|t1|1 2 3|f",
    ),
    (
        "SELECT count(*) FROM pg_get_publication_tables(VARIADIC ARRAY['p', 'q'])",
        "2",
    ),
    (
        "SELECT (pg_get_publication_tables('q')).attrs::text",
        "1 2 3",
    ),
];
const PUBREN: &[(&str, &str)] = &[
    ("SET client_min_messages = error", "SET"),
    ("CREATE SCHEMA ps", "CREATE SCHEMA"),
    ("CREATE TABLE ps.t (a int)", "CREATE TABLE"),
    ("CREATE TABLE u (a int, b int)", "CREATE TABLE"),
    (
        "CREATE PUBLICATION p FOR TABLES IN SCHEMA ps, TABLE u WHERE (a > 0)",
        "CREATE PUBLICATION",
    ),
    (
        "SELECT n.nspname, pn.oid = (SELECT max(oid) FROM pg_publication_namespace) FROM pg_publication_namespace pn JOIN pg_namespace n ON n.oid = pn.pnnspid",
        "ps|t",
    ),
    ("ALTER SCHEMA ps RENAME TO ps2", "ALTER SCHEMA"),
    (
        "SELECT p.pubname, n.nspname FROM pg_publication_namespace pn JOIN pg_publication p ON p.oid = pn.pnpubid JOIN pg_namespace n ON n.oid = pn.pnnspid",
        "p|ps2",
    ),
    (
        "SELECT pubname, schemaname, tablename, attnames::text, rowfilter FROM pg_publication_tables ORDER BY 2, 3",
        "p|ps2|t|{a}|\np|public|u|{a,b}|(a > 0)",
    ),
    ("ALTER PUBLICATION p RENAME TO p2", "ALTER PUBLICATION"),
    (
        "SELECT p.pubname, r.prrelid::regclass, pg_get_expr(r.prqual, r.prrelid) FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid",
        "p2|u|(a > 0)",
    ),
    ("ALTER TABLE u SET SCHEMA ps2", "ALTER TABLE"),
    (
        "SELECT pubname, schemaname, tablename, rowfilter FROM pg_publication_tables ORDER BY 2, 3",
        "p2|ps2|t|\np2|ps2|u|",
    ),
    (
        "SELECT p.pubname, r.prrelid::regclass FROM pg_publication_rel r JOIN pg_publication p ON p.oid = r.prpubid",
        "p2|ps2.u",
    ),
    ("DROP PUBLICATION p2", "DROP PUBLICATION"),
    ("SELECT count(*) FROM pg_publication_rel", "0"),
    ("DROP PUBLICATION IF EXISTS p2", "DROP PUBLICATION"),
];
