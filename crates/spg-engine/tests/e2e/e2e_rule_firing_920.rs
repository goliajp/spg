//! 9.2.0 — a rule fires, or not, the way a trigger does, as on PostgreSQL
//! 18.6: `ALTER TABLE t { ENABLE [REPLICA | ALWAYS] | DISABLE } RULE r`
//! sets `pg_rewrite.ev_enabled`, a disabled rule rewrites nothing, and
//! `session_replication_role` picks between the rest. A view's rules and
//! triggers cannot be switched. The four statements were syntax errors,
//! and `ALTER VIEW v DISABLE RULE …` was accepted and did nothing.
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
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg);
            format!("ERROR:  {code}: {msg}")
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
            continue;
        }
        let coded = want.as_bytes().get(13) == Some(&b':');
        let got = match got.strip_prefix("ERROR:  ") {
            Some(rest) if !coded => format!("ERROR:  {}", rest.get(7..).unwrap_or(rest)),
            _ => got,
        };
        assert_eq!(&got, want, "{sql}");
    }
}

#[test]
fn a_rule_fires_by_its_state_and_the_session_role() {
    check(RULES);
}

#[test]
fn a_replaced_or_renamed_rule_keeps_its_state() {
    check(RULES3);
}

#[test]
fn rules_and_event_triggers_in_a_replica_session() {
    check(SRR3);
}

#[test]
fn a_views_rules_and_triggers_cannot_be_switched() {
    check(VIEWALTER);
}

const RULES: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT a FROM t", "CREATE VIEW"),
    (
        "CREATE RULE r_o AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r_o')",
        "CREATE RULE",
    ),
    (
        "CREATE RULE r_r AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r_r')",
        "CREATE RULE",
    ),
    (
        "CREATE RULE r_a AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r_a')",
        "CREATE RULE",
    ),
    (
        "CREATE RULE r_d AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r_d')",
        "CREATE RULE",
    ),
    ("ALTER TABLE t ENABLE REPLICA RULE r_r", "ALTER TABLE"),
    ("ALTER TABLE t ENABLE ALWAYS RULE r_a", "ALTER TABLE"),
    ("ALTER TABLE t DISABLE RULE r_d", "ALTER TABLE"),
    (
        "ALTER TABLE t DISABLE REPLICA RULE r_o",
        "ERROR:  syntax error at or near \"REPLICA\"",
    ),
    (
        "ALTER TABLE t ENABLE RULE nosuch",
        "ERROR:  rule \"nosuch\" for relation \"t\" does not exist",
    ),
    (
        "ALTER TABLE t DISABLE RULE ALL",
        "ERROR:  syntax error at or near \"ALL\"",
    ),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY 1",
        "r_a|A\nr_d|D\nr_o|O\nr_r|R",
    ),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 'v'::regclass",
        "_RETURN|O",
    ),
    ("INSERT INTO t VALUES (1)", "INSERT 0 1"),
    ("SELECT msg FROM audit ORDER BY 1", "r_a\nr_o"),
    ("TRUNCATE audit", "TRUNCATE TABLE"),
    ("SET session_replication_role = replica", "SET"),
    ("INSERT INTO t VALUES (2)", "INSERT 0 1"),
    ("SELECT msg FROM audit ORDER BY 1", "r_a\nr_r"),
    ("SELECT * FROM v ORDER BY 1", "1\n2"),
    ("SET session_replication_role = local", "SET"),
    ("TRUNCATE audit", "TRUNCATE TABLE"),
    ("INSERT INTO t VALUES (3)", "INSERT 0 1"),
    ("SELECT msg FROM audit ORDER BY 1", "r_a\nr_o"),
    ("RESET session_replication_role", "RESET"),
    ("ALTER TABLE t ENABLE RULE r_d", "ALTER TABLE"),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY 1",
        "r_a|A\nr_d|O\nr_o|O\nr_r|R",
    ),
    (
        "ALTER VIEW v DISABLE RULE \"_RETURN\"",
        "ERROR:  ALTER action DISABLE RULE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v DISABLE RULE \"_RETURN\"",
        "ERROR:  ALTER action DISABLE RULE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    ("SELECT * FROM v ORDER BY 1", "1\n2\n3"),
    ("CREATE ROLE bob", "CREATE ROLE"),
    ("GRANT ALL ON t TO bob", "GRANT"),
    ("SET ROLE bob", "SET"),
    (
        "ALTER TABLE t DISABLE RULE r_o",
        "ERROR:  must be owner of table t",
    ),
    ("RESET ROLE", "RESET"),
];

const RULES3: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE RULE r AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r')",
        "CREATE RULE",
    ),
    (
        "CREATE RULE q AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('q')",
        "CREATE RULE",
    ),
    ("ALTER TABLE t DISABLE RULE r", "ALTER TABLE"),
    ("ALTER TABLE t ENABLE ALWAYS RULE q", "ALTER TABLE"),
    (
        "CREATE OR REPLACE RULE r AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('r2')",
        "CREATE RULE",
    ),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY 1",
        "q|A\nr|D",
    ),
    ("ALTER RULE q ON t RENAME TO q2", "ALTER RULE"),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY 1",
        "q2|A\nr|D",
    ),
];

const SRR3: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION ef() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO audit VALUES (TG_TAG); END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE EVENT TRIGGER e_o ON ddl_command_end EXECUTE FUNCTION ef()",
        "CREATE EVENT TRIGGER",
    ),
    (
        "CREATE RULE r_o AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('rule_o')",
        "CREATE RULE",
    ),
    (
        "CREATE RULE r_r AS ON INSERT TO t DO ALSO INSERT INTO audit VALUES ('rule_r')",
        "CREATE RULE",
    ),
    ("ALTER TABLE t ENABLE REPLICA RULE r_r", "ALTER TABLE"),
    (
        "SELECT rulename, ev_enabled FROM pg_rewrite WHERE ev_class = 't'::regclass ORDER BY 1",
        "r_o|O\nr_r|R",
    ),
    ("SET session_replication_role = replica", "SET"),
    ("CREATE TABLE x1 (a int)", "CREATE TABLE"),
    ("INSERT INTO t VALUES (1)", "INSERT 0 1"),
    (
        "SELECT msg FROM audit ORDER BY 1",
        "ALTER TABLE\nCREATE RULE\nCREATE RULE\nrule_r",
    ),
    ("TRUNCATE audit", "TRUNCATE TABLE"),
    (
        "ALTER EVENT TRIGGER e_o ENABLE REPLICA",
        "ALTER EVENT TRIGGER",
    ),
    ("CREATE TABLE x2 (a int)", "CREATE TABLE"),
    ("SELECT msg FROM audit ORDER BY 1", "CREATE TABLE"),
    ("SET session_replication_role = origin", "SET"),
    ("CREATE TABLE x3 (a int)", "CREATE TABLE"),
    ("SELECT msg FROM audit ORDER BY 1", "CREATE TABLE"),
    ("SELECT evtname, evtenabled FROM pg_event_trigger", "e_o|R"),
];

const VIEWALTER: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT a FROM t", "CREATE VIEW"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER vt INSTEAD OF INSERT ON v FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "ALTER VIEW v DISABLE TRIGGER vt",
        "ERROR:  ALTER action DISABLE TRIGGER cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v DISABLE TRIGGER vt",
        "ERROR:  ALTER action DISABLE TRIGGER cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ENABLE ALWAYS RULE \"_RETURN\"",
        "ERROR:  ALTER action ENABLE ALWAYS RULE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ENABLE REPLICA RULE nosuch",
        "ERROR:  ALTER action ENABLE REPLICA RULE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v DISABLE RULE nosuch",
        "ERROR:  ALTER action DISABLE RULE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW nosuch DISABLE RULE r",
        "ERROR:  relation \"nosuch\" does not exist",
    ),
    ("ALTER VIEW IF EXISTS nosuch DISABLE RULE r", "ALTER VIEW"),
];
