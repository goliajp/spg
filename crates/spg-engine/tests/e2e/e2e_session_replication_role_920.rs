//! 9.2.0 — `session_replication_role` decides which triggers fire, as on
//! PostgreSQL 18.6: a trigger enabled REPLICA fires only in a `replica`
//! session, one enabled ALWAYS in every session, an ordinary one in every
//! session but a replica one. A replica session enforces no foreign key,
//! on either side. The parameter takes origin, replica or local and no
//! other value. Before, REPLICA and ALWAYS were plain ENABLE and the
//! parameter changed nothing.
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
            // the wire sends DETAIL as its own field, psql its own line
            format!(
                "ERROR:  {code}: {}",
                msg.replace(" DETAIL: ", "\nDETAIL:  ")
            )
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
fn a_replica_session_fires_only_replica_and_always_triggers() {
    check(SRR);
}

#[test]
fn a_replica_session_enforces_no_foreign_key() {
    check(SRR2);
}

#[test]
fn replica_and_always_name_one_trigger() {
    check(SRR5);
}

#[test]
fn a_replica_delete_cascades_nowhere_so_no_child_trigger_fires() {
    check(SRR6);
}

#[test]
fn a_replica_key_update_leaves_its_references_alone() {
    check(SRR7);
}

#[test]
fn event_triggers_follow_the_session_role_too() {
    check(SRR8);
}

const SRR: &[(&str, &str)] = &[
    ("CREATE TABLE log (msg text)", "CREATE TABLE"),
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO log VALUES (TG_NAME || ':' || TG_OP || ':' || TG_WHEN || ':' || TG_LEVEL); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER t_origin BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_stmt AFTER INSERT ON t FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_replica BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_always BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_off BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "ALTER TABLE t ENABLE REPLICA TRIGGER t_replica",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE t ENABLE ALWAYS TRIGGER t_always",
        "ALTER TABLE",
    ),
    ("ALTER TABLE t DISABLE TRIGGER t_off", "ALTER TABLE"),
    (
        "SELECT tgname, tgenabled FROM pg_trigger WHERE tgrelid = 't'::regclass ORDER BY 1",
        "t_always|A\nt_off|D\nt_origin|O\nt_replica|R\nt_stmt|O",
    ),
    ("INSERT INTO t VALUES (1)", "INSERT 0 1"),
    (
        "SELECT msg FROM log ORDER BY 1",
        "t_always:INSERT:BEFORE:ROW\nt_origin:INSERT:BEFORE:ROW\nt_stmt:INSERT:AFTER:STATEMENT",
    ),
    ("DELETE FROM log", "DELETE 3"),
    ("SET session_replication_role = replica", "SET"),
    ("SHOW session_replication_role", "replica"),
    ("INSERT INTO t VALUES (2)", "INSERT 0 1"),
    (
        "SELECT msg FROM log ORDER BY 1",
        "t_always:INSERT:BEFORE:ROW\nt_replica:INSERT:BEFORE:ROW",
    ),
    ("DELETE FROM log", "DELETE 2"),
    ("SET session_replication_role = local", "SET"),
    ("INSERT INTO t VALUES (3)", "INSERT 0 1"),
    (
        "SELECT msg FROM log ORDER BY 1",
        "t_always:INSERT:BEFORE:ROW\nt_origin:INSERT:BEFORE:ROW\nt_stmt:INSERT:AFTER:STATEMENT",
    ),
    ("DELETE FROM log", "DELETE 3"),
    ("SET session_replication_role = origin", "SET"),
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    ("CREATE TABLE c (pid int REFERENCES p)", "CREATE TABLE"),
    (
        "CREATE TABLE cc (pid int REFERENCES p ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    ("INSERT INTO p VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO c VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO cc VALUES (1)", "INSERT 0 1"),
    ("SET session_replication_role = replica", "SET"),
    ("INSERT INTO c VALUES (99)", "INSERT 0 1"),
    ("DELETE FROM p WHERE id = 1", "DELETE 1"),
    (
        "SELECT (SELECT count(*) FROM p), (SELECT count(*) FROM c), (SELECT count(*) FROM cc)",
        "0|2|1",
    ),
    ("UPDATE c SET pid = 77", "UPDATE 2"),
    ("SET session_replication_role = origin", "SET"),
    ("SELECT * FROM c ORDER BY 1", "77\n77"),
    (
        "INSERT INTO c VALUES (98)",
        "ERROR:  23503: insert or update on table \"c\" violates foreign key constraint \"c_pid_fkey\"\nDETAIL:  Key (pid)=(98) is not present in table \"p\".",
    ),
    (
        "SET session_replication_role = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"session_replication_role\": \"bogus\"\nHINT:  Available values: origin, replica, local.",
    ),
    ("RESET session_replication_role", "RESET"),
    ("SHOW session_replication_role", "origin"),
];

const SRR2: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO audit VALUES (TG_NAME || ':' || TG_OP); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER t_s AFTER INSERT ON p FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER t_rs AFTER INSERT ON p FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("ALTER TABLE p ENABLE REPLICA TRIGGER t_rs", "ALTER TABLE"),
    ("SET session_replication_role = 'REPLICA'", "SET"),
    ("SHOW session_replication_role", "replica"),
    ("INSERT INTO p VALUES (1)", "INSERT 0 1"),
    ("SELECT msg FROM audit ORDER BY 1", "t_rs:INSERT"),
    ("SET session_replication_role = origin", "SET"),
    ("BEGIN", "BEGIN"),
    ("SET LOCAL session_replication_role = replica", "SET"),
    ("INSERT INTO c VALUES (777)", "INSERT 0 1"),
    ("SHOW session_replication_role", "replica"),
    ("COMMIT", "COMMIT"),
    ("SHOW session_replication_role", "origin"),
    ("SELECT pid FROM c ORDER BY 1", "777"),
    (
        "SELECT setting, context, enumvals FROM pg_settings WHERE name = 'session_replication_role'",
        "origin|superuser|{origin,replica,local}",
    ),
    (
        "SET session_replication_role = repl",
        "ERROR:  invalid value for parameter \"session_replication_role\": \"repl\"\nHINT:  Available values: origin, replica, local.",
    ),
    (
        "SET session_replication_role = 1",
        "ERROR:  invalid value for parameter \"session_replication_role\": \"1\"\nHINT:  Available values: origin, replica, local.",
    ),
    ("CREATE ROLE bob", "CREATE ROLE"),
    ("GRANT ALL ON p, c, audit TO bob", "GRANT"),
    ("SET ROLE bob", "SET"),
    (
        "SET session_replication_role = replica",
        "ERROR:  permission denied to set parameter \"session_replication_role\"",
    ),
    (
        "SET session_replication_role = origin",
        "ERROR:  permission denied to set parameter \"session_replication_role\"",
    ),
    (
        "RESET session_replication_role",
        "ERROR:  permission denied to set parameter \"session_replication_role\"",
    ),
    ("SHOW session_replication_role", "origin"),
    ("RESET ROLE", "RESET"),
    ("SET session_replication_role = replica", "SET"),
    ("SET ROLE bob", "SET"),
    ("INSERT INTO c VALUES (555)", "INSERT 0 1"),
    (
        "SET session_replication_role = origin",
        "ERROR:  permission denied to set parameter \"session_replication_role\"",
    ),
    ("RESET ROLE", "RESET"),
    ("SELECT pid FROM c ORDER BY 1", "555\n777"),
    ("ALTER TABLE c DISABLE TRIGGER ALL", "ALTER TABLE"),
    ("INSERT INTO c VALUES (444)", "INSERT 0 1"),
    ("ALTER TABLE c ENABLE TRIGGER ALL", "ALTER TABLE"),
    ("SELECT pid FROM c ORDER BY 1", "444\n555\n777"),
];

const SRR5: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id), u int UNIQUE)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO audit VALUES (TG_NAME || ':' || TG_OP); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER replica BEFORE INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER always BEFORE INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("ALTER TABLE c DISABLE TRIGGER replica", "ALTER TABLE"),
    (
        "ALTER TABLE c DISABLE REPLICA TRIGGER always",
        "ERROR:  syntax error at or near \"REPLICA\"",
    ),
    (
        "ALTER TABLE c ENABLE ALWAYS TRIGGER ALL",
        "ERROR:  syntax error at or near \"ALL\"",
    ),
    (
        "SELECT tgname, tgenabled FROM pg_trigger WHERE tgrelid = 'c'::regclass AND NOT tgisinternal ORDER BY 1",
        "always|O\nreplica|D",
    ),
    (
        "ALTER TABLE c ENABLE REPLICA TRIGGER USER",
        "ERROR:  syntax error at or near \"USER\"",
    ),
    (
        "SELECT tgname, tgenabled FROM pg_trigger WHERE tgrelid = 'c'::regclass AND NOT tgisinternal ORDER BY 1",
        "always|O\nreplica|D",
    ),
    ("ALTER TABLE c ENABLE TRIGGER replica", "ALTER TABLE"),
    (
        "SELECT tgname, tgenabled FROM pg_trigger WHERE tgrelid = 'c'::regclass AND NOT tgisinternal ORDER BY 1",
        "always|O\nreplica|O",
    ),
    ("BEGIN", "BEGIN"),
    ("SET LOCAL session_replication_role = replica", "SET"),
    ("CREATE TABLE side (a int)", "CREATE TABLE"),
    ("INSERT INTO c VALUES (100, 1)", "INSERT 0 1"),
    ("COMMIT", "COMMIT"),
    ("SET session_replication_role = replica", "SET"),
    (
        "INSERT INTO c VALUES (300, 2) ON CONFLICT (u) DO UPDATE SET pid = 301",
        "INSERT 0 1",
    ),
    (
        "INSERT INTO c VALUES (400, 4) ON CONFLICT (u) DO NOTHING",
        "INSERT 0 1",
    ),
    ("UPDATE c SET pid = 500 WHERE u = 4", "UPDATE 1"),
    ("SELECT pid, u FROM c ORDER BY u", "100|1\n300|2\n500|4"),
    ("SELECT msg FROM audit ORDER BY 1", ""),
    ("RESET session_replication_role", "RESET"),
    (
        "UPDATE c SET pid = 600 WHERE u = 4",
        "ERROR:  insert or update on table \"c\" violates foreign key constraint \"c_pid_fkey\"\nDETAIL:  Key (pid)=(600) is not present in table \"p\".",
    ),
    ("SET session_replication_role = 'local'", "SET"),
    ("SHOW session_replication_role", "local"),
    ("SET session_replication_role TO DEFAULT", "SET"),
    ("SHOW session_replication_role", "origin"),
    (
        "SET session_replication_role = ' replica'",
        "ERROR:  invalid value for parameter \"session_replication_role\": \" replica\"\nHINT:  Available values: origin, replica, local.",
    ),
    (
        "SET session_replication_role = ''",
        "ERROR:  invalid value for parameter \"session_replication_role\": \"\"\nHINT:  Available values: origin, replica, local.",
    ),
    (
        "SELECT set_config('session_replication_role', 'Replica', false)",
        "replica",
    ),
    (
        "SELECT current_setting('session_replication_role')",
        "replica",
    ),
    (
        "SELECT set_config('session_replication_role', 'nope', false)",
        "ERROR:  invalid value for parameter \"session_replication_role\": \"nope\"\nHINT:  Available values: origin, replica, local.",
    ),
];

const SRR6: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE CASCADE)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO audit VALUES (TG_NAME || ':' || TG_OP); RETURN NULL; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER c_s AFTER DELETE ON c FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER p_s AFTER DELETE ON p FOR EACH STATEMENT EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("ALTER TABLE c ENABLE ALWAYS TRIGGER c_s", "ALTER TABLE"),
    ("ALTER TABLE p ENABLE ALWAYS TRIGGER p_s", "ALTER TABLE"),
    ("INSERT INTO p VALUES (1), (2)", "INSERT 0 2"),
    ("INSERT INTO c VALUES (1), (2)", "INSERT 0 2"),
    ("SET session_replication_role = replica", "SET"),
    ("DELETE FROM p WHERE id = 1", "DELETE 1"),
    ("SELECT msg FROM audit ORDER BY 1", "p_s:DELETE"),
    ("SELECT count(*) FROM c", "2"),
    ("SET session_replication_role = origin", "SET"),
    ("DELETE FROM p WHERE id = 2", "DELETE 1"),
    (
        "SELECT msg FROM audit ORDER BY 1",
        "c_s:DELETE\np_s:DELETE\np_s:DELETE",
    ),
    ("SELECT count(*) FROM c", "1"),
];

const SRR7: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON UPDATE CASCADE)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE d (pid int REFERENCES p(id))", "CREATE TABLE"),
    ("INSERT INTO p VALUES (1), (2)", "INSERT 0 2"),
    ("INSERT INTO c VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO d VALUES (2)", "INSERT 0 1"),
    ("SET session_replication_role = replica", "SET"),
    ("UPDATE p SET id = 10 WHERE id = 1", "UPDATE 1"),
    ("UPDATE p SET id = 20 WHERE id = 2", "UPDATE 1"),
    ("SELECT pid FROM c", "1"),
    ("SELECT pid FROM d", "2"),
    ("SET session_replication_role = origin", "SET"),
    ("UPDATE p SET id = 30 WHERE id = 10", "UPDATE 1"),
    ("SELECT pid FROM c", "1"),
    ("UPDATE p SET id = 40 WHERE id = 20", "UPDATE 1"),
];

const SRR8: &[(&str, &str)] = &[
    ("CREATE TABLE audit (msg text)", "CREATE TABLE"),
    (
        "CREATE FUNCTION ef() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO audit VALUES (TG_TAG); END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE EVENT TRIGGER e_o ON ddl_command_end EXECUTE FUNCTION ef()",
        "CREATE EVENT TRIGGER",
    ),
    ("SET session_replication_role = replica", "SET"),
    ("CREATE TABLE x1 (a int)", "CREATE TABLE"),
    ("SELECT msg FROM audit ORDER BY 1", ""),
    (
        "ALTER EVENT TRIGGER e_o ENABLE REPLICA",
        "ALTER EVENT TRIGGER",
    ),
    ("CREATE TABLE x2 (a int)", "CREATE TABLE"),
    ("SELECT msg FROM audit ORDER BY 1", "CREATE TABLE"),
    ("SET session_replication_role = origin", "SET"),
    ("CREATE TABLE x3 (a int)", "CREATE TABLE"),
    ("SELECT msg FROM audit ORDER BY 1", "CREATE TABLE"),
    (
        "ALTER EVENT TRIGGER e_o ENABLE ALWAYS",
        "ALTER EVENT TRIGGER",
    ),
    ("CREATE TABLE x4 (a int)", "CREATE TABLE"),
    (
        "SELECT msg FROM audit ORDER BY 1",
        "CREATE TABLE\nCREATE TABLE",
    ),
    ("SELECT evtname, evtenabled FROM pg_event_trigger", "e_o|A"),
];
