//! 9.2.0 — a foreign key is four internal triggers in `pg_trigger`, as on
//! PostgreSQL 18.6: two checks on the referencing table, two actions on
//! the referenced one, named `RI_ConstraintTrigger_{c|a}_<oid>` and
//! running `RI_FKey_*`. `DISABLE TRIGGER ALL` switches them off with the
//! table's own, which `pg_dump --disable-triggers` relies on to load rows
//! in any order; only a superuser may. Trigger oids now stay put across
//! renames and other triggers' drops.
//!
//! The cases' expected text is PostgreSQL 18.6's output, as psql prints it
//! unaligned; where it was captured without the SQLSTATE, the code is left
//! out of the comparison, and an oid inside a trigger's name is compared
//! as `N`.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

pub(crate) fn run(e: &mut Engine, sql: &str) -> String {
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
            // the wire sends DETAIL as its own field, psql its own line
            format!(
                "ERROR:  {code}: {}",
                msg.replace(" DETAIL: ", "\nDETAIL:  ")
            )
        }
    }
}

/// `RI_ConstraintTrigger_c_16396` as `RI_ConstraintTrigger_c_N`.
fn unnumbered(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("RI_ConstraintTrigger_") {
        let (head, tail) = rest.split_at(i + "RI_ConstraintTrigger_".len() + 2);
        out.push_str(head);
        rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() < tail.len() {
            out.push('N');
        }
    }
    out.push_str(rest);
    out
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
        assert_eq!(unnumbered(&got), unnumbered(want), "{sql}");
    }
}

#[test]
fn disable_trigger_all_switches_a_tables_keys_off() {
    check(RIALL);
}

#[test]
fn each_key_lists_its_four_internal_triggers() {
    check(RIPROBE);
}

#[test]
fn an_internal_trigger_prints_as_a_constraint_trigger() {
    check(RIDEF);
    check(RIDEF2);
}

#[test]
fn the_ri_functions_are_regprocs() {
    check(REGP);
}

#[test]
fn a_trigger_keeps_its_oid() {
    check(RISTABLE);
}

#[test]
fn rows_loaded_past_a_disabled_key_commit_unchecked() {
    check(RITX);
}

const RIALL: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE",
    ),
    (
        "SELECT tgrelid::regclass, tgname ~ '^RI_ConstraintTrigger_[ac]_[0-9]+$' AS named, tgfoid::regproc, tgtype, tgenabled, tgisinternal, tgconstrrelid::regclass, tgconstraint = (SELECT oid FROM pg_constraint WHERE conname = 'c_pid_fkey') AS con, tgdeferrable, tginitdeferred, tgnargs FROM pg_trigger ORDER BY tgfoid::regproc::text",
        "p|t|\"RI_FKey_cascade_del\"|9|O|t|c|t|f|f|0\nc|t|\"RI_FKey_check_ins\"|5|O|t|p|t|t|t|0\nc|t|\"RI_FKey_check_upd\"|17|O|t|p|t|t|t|0\np|t|\"RI_FKey_noaction_upd\"|17|O|t|c|t|t|t|0",
    ),
    ("INSERT INTO p VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO c VALUES (1)", "INSERT 0 1"),
    ("ALTER TABLE c DISABLE TRIGGER ALL", "ALTER TABLE"),
    (
        "SELECT tgrelid::regclass, tgfoid::regproc, tgenabled FROM pg_trigger ORDER BY 2",
        "c|\"RI_FKey_check_ins\"|D\nc|\"RI_FKey_check_upd\"|D\np|\"RI_FKey_cascade_del\"|O\np|\"RI_FKey_noaction_upd\"|O",
    ),
    ("INSERT INTO c VALUES (99)", "INSERT 0 1"),
    ("ALTER TABLE c ENABLE TRIGGER ALL", "ALTER TABLE"),
    ("SELECT pid FROM c ORDER BY 1", "1\n99"),
    ("ALTER TABLE p DISABLE TRIGGER ALL", "ALTER TABLE"),
    ("DELETE FROM p WHERE id = 1", "DELETE 1"),
    ("SELECT pid FROM c ORDER BY 1", "1\n99"),
    ("ALTER TABLE p ENABLE TRIGGER ALL", "ALTER TABLE"),
    ("ALTER TABLE c DISABLE TRIGGER USER", "ALTER TABLE"),
    (
        "INSERT INTO c VALUES (98)",
        "ERROR:  insert or update on table \"c\" violates foreign key constraint \"c_pid_fkey\"\nDETAIL:  Key (pid)=(98) is not present in table \"p\".",
    ),
    (
        "ALTER TABLE c ENABLE REPLICA TRIGGER ALL",
        "ERROR:  syntax error at or near \"ALL\"",
    ),
    ("CREATE ROLE bob", "CREATE ROLE"),
    ("ALTER TABLE c OWNER TO bob", "ALTER TABLE"),
    ("SET ROLE bob", "SET"),
    (
        "ALTER TABLE c DISABLE TRIGGER ALL",
        "ERROR:  permission denied: \"RI_ConstraintTrigger_c_16396\" is a system trigger",
    ),
    ("ALTER TABLE c DISABLE TRIGGER USER", "ALTER TABLE"),
    ("RESET ROLE", "RESET"),
    (
        "SELECT tgname FROM pg_trigger WHERE tgrelid = 'c'::regclass AND NOT tgisinternal",
        "",
    ),
    ("DROP TABLE c", "DROP TABLE"),
    ("SELECT count(*) FROM pg_trigger", "0"),
];

const RIPROBE: &[(&str, &str)] = &[
    (
        "SELECT oid, proname, prorettype::regtype, pronargs, provolatile, proisstrict FROM pg_proc WHERE proname LIKE 'RI_FKey%' ORDER BY oid",
        "1644|RI_FKey_check_ins|trigger|0|v|t\n1645|RI_FKey_check_upd|trigger|0|v|t\n1646|RI_FKey_cascade_del|trigger|0|v|t\n1647|RI_FKey_cascade_upd|trigger|0|v|t\n1648|RI_FKey_restrict_del|trigger|0|v|t\n1649|RI_FKey_restrict_upd|trigger|0|v|t\n1650|RI_FKey_setnull_del|trigger|0|v|t\n1651|RI_FKey_setnull_upd|trigger|0|v|t\n1652|RI_FKey_setdefault_del|trigger|0|v|t\n1653|RI_FKey_setdefault_upd|trigger|0|v|t\n1654|RI_FKey_noaction_del|trigger|0|v|t\n1655|RI_FKey_noaction_upd|trigger|0|v|t",
    ),
    (
        "CREATE TABLE p (id int PRIMARY KEY, u int UNIQUE)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE RESTRICT ON UPDATE SET NULL DEFERRABLE, uu int REFERENCES p(u) ON DELETE SET DEFAULT ON UPDATE NO ACTION DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE",
    ),
    (
        "SELECT t.tgrelid::regclass, t.tgfoid::regproc, t.tgtype, t.tgconstrrelid::regclass, t.tgconstrindid::regclass, con.conname, t.tgdeferrable, t.tginitdeferred, t.tgattr, t.tgargs, t.tgqual IS NULL, t.tgparentid, t.tgoldtable, t.tgnewtable FROM pg_trigger t JOIN pg_constraint con ON con.oid = t.tgconstraint ORDER BY con.conname, t.oid",
        "p|\"RI_FKey_restrict_del\"|9|c|p_pkey|c_pid_fkey|f|f||\\x|t|0||\np|\"RI_FKey_setnull_upd\"|17|c|p_pkey|c_pid_fkey|f|f||\\x|t|0||\nc|\"RI_FKey_check_ins\"|5|p|p_pkey|c_pid_fkey|t|f||\\x|t|0||\nc|\"RI_FKey_check_upd\"|17|p|p_pkey|c_pid_fkey|t|f||\\x|t|0||\np|\"RI_FKey_setdefault_del\"|9|c|p_u_key|c_uu_fkey|f|f||\\x|t|0||\np|\"RI_FKey_noaction_upd\"|17|c|p_u_key|c_uu_fkey|t|t||\\x|t|0||\nc|\"RI_FKey_check_ins\"|5|p|p_u_key|c_uu_fkey|t|t||\\x|t|0||\nc|\"RI_FKey_check_upd\"|17|p|p_u_key|c_uu_fkey|t|t||\\x|t|0||",
    ),
    (
        "SELECT conname, conindid::regclass FROM pg_constraint WHERE contype = 'f' ORDER BY 1",
        "c_pid_fkey|p_pkey\nc_uu_fkey|p_u_key",
    ),
    (
        "SELECT count(*) FROM pg_trigger t WHERE t.tgname = 'RI_ConstraintTrigger_' || CASE WHEN t.tgrelid = 'c'::regclass THEN 'c' ELSE 'a' END || '_' || t.oid",
        "8",
    ),
    (
        "SELECT tgname = 'RI_ConstraintTrigger_c_' || oid FROM pg_trigger WHERE tgrelid = 'c'::regclass LIMIT 1",
        "t",
    ),
    (
        "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgfoid = 'RI_FKey_check_ins'::regproc ORDER BY 1",
        "ERROR:  function \"RI_FKey_check_ins\" does not exist",
    ),
    (
        "SELECT obj_description(oid, 'pg_trigger') FROM pg_trigger LIMIT 1",
        "",
    ),
];

const RIDEF: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE",
    ),
    (
        "SELECT regexp_replace(pg_get_triggerdef(oid), '_[0-9]+\"', '_N\"') FROM pg_trigger ORDER BY oid",
        "CREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER DELETE ON public.p FROM c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_cascade_del\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER UPDATE ON public.p FROM c DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_upd\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER INSERT ON public.c FROM p DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_ins\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER UPDATE ON public.c FROM p DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_upd\"()",
    ),
    (
        "SELECT regexp_replace(pg_get_triggerdef(oid, true), '_[0-9]+\"', '_N\"') FROM pg_trigger ORDER BY oid",
        "CREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER DELETE ON p FROM c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_cascade_del\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER UPDATE ON p FROM c DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_upd\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER INSERT ON c FROM p DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_ins\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER UPDATE ON c FROM p DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_upd\"()",
    ),
    (
        "SELECT 'left'::regproc::oid::regproc, 'overlay(text,text,integer)'::regprocedure::oid::regproc, 'Upper'::regproc",
        "ERROR:  more than one function named \"Upper\"",
    ),
    (
        "SELECT '\"RI_FKey_check_ins\"'::regproc::oid, 'pg_catalog.\"RI_FKey_check_ins\"'::regproc::oid",
        "1644|1644",
    ),
    (
        "SELECT 'RI_FKey_check_ins'::regproc",
        "ERROR:  function \"RI_FKey_check_ins\" does not exist",
    ),
];

const RIDEF2: &[(&str, &str)] = &[
    ("CREATE SCHEMA s", "CREATE SCHEMA"),
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE s.c (pid int REFERENCES p(id))",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER tr AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER tr2 AFTER INSERT ON s.c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "SELECT regexp_replace(pg_get_triggerdef(oid, true), '_[0-9]+\"', '_N\"') FROM pg_trigger ORDER BY tgname",
        "CREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER DELETE ON p FROM s.c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_del\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER UPDATE ON p FROM s.c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_upd\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER INSERT ON s.c FROM p NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_ins\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER UPDATE ON s.c FROM p NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_upd\"()\nCREATE TRIGGER tr AFTER INSERT ON p FOR EACH ROW EXECUTE FUNCTION tf()\nCREATE TRIGGER tr2 AFTER INSERT ON s.c FOR EACH ROW EXECUTE FUNCTION tf()",
    ),
    (
        "SELECT regexp_replace(pg_get_triggerdef(oid, false), '_[0-9]+\"', '_N\"') FROM pg_trigger ORDER BY tgname",
        "CREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER DELETE ON public.p FROM s.c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_del\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_a_N\" AFTER UPDATE ON public.p FROM s.c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_noaction_upd\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER INSERT ON s.c FROM p NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_ins\"()\nCREATE CONSTRAINT TRIGGER \"RI_ConstraintTrigger_c_N\" AFTER UPDATE ON s.c FROM p NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION \"RI_FKey_check_upd\"()\nCREATE TRIGGER tr AFTER INSERT ON public.p FOR EACH ROW EXECUTE FUNCTION tf()\nCREATE TRIGGER tr2 AFTER INSERT ON s.c FOR EACH ROW EXECUTE FUNCTION tf()",
    ),
];

const REGP: &[(&str, &str)] = &[
    (
        "SELECT 1291::regproc, 1644::regproc, 2077::regproc",
        "suppress_redundant_updates_trigger|\"RI_FKey_check_ins\"|pg_catalog.current_setting",
    ),
    (
        "SELECT 1291::oid::regproc",
        "suppress_redundant_updates_trigger",
    ),
    ("SELECT '\"RI_FKey_check_ins\"'::regproc::oid", "1644"),
    (
        "SELECT 'suppress_redundant_updates_trigger'::regproc::oid",
        "1291",
    ),
];

const RISTABLE: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int CONSTRAINT k REFERENCES p(id))",
        "CREATE TABLE",
    ),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER a1 AFTER INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER a2 AFTER INSERT ON c FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TABLE snap AS SELECT oid AS o, tgname FROM pg_trigger",
        "SELECT 6",
    ),
    ("SELECT count(*) FROM snap", "6"),
    ("DROP TRIGGER a1 ON c", "DROP TRIGGER"),
    ("ALTER TRIGGER a2 ON c RENAME TO b2", "ALTER TRIGGER"),
    ("ALTER TABLE c RENAME CONSTRAINT k TO k2", "ALTER TABLE"),
    (
        "SELECT count(*) FROM pg_trigger t JOIN snap s ON s.o = t.oid",
        "5",
    ),
    (
        "SELECT s.tgname, t.tgname FROM pg_trigger t JOIN snap s ON s.o = t.oid AND s.tgname <> t.tgname",
        "a2|b2",
    ),
    (
        "SELECT count(*) FROM pg_trigger t JOIN pg_constraint k ON k.oid = t.tgconstraint WHERE k.conname = 'k2'",
        "4",
    ),
    (
        "SELECT count(*) FROM pg_trigger WHERE tgname = 'RI_ConstraintTrigger_' || CASE WHEN tgrelid = 'c'::regclass THEN 'c' ELSE 'a' END || '_' || oid",
        "4",
    ),
    ("ALTER TABLE c DROP CONSTRAINT k2", "ALTER TABLE"),
    ("SELECT tgname FROM pg_trigger", "b2"),
    (
        "ALTER TABLE c ADD FOREIGN KEY (pid) REFERENCES p(id) ON DELETE SET NULL",
        "ALTER TABLE",
    ),
    (
        "SELECT tgrelid::regclass, tgfoid::regproc FROM pg_trigger WHERE tgisinternal ORDER BY oid",
        "p|\"RI_FKey_setnull_del\"\np|\"RI_FKey_noaction_upd\"\nc|\"RI_FKey_check_ins\"\nc|\"RI_FKey_check_upd\"",
    ),
    (
        "SELECT count(*) FROM pg_trigger t JOIN snap s ON s.o = t.oid",
        "1",
    ),
    ("DROP TABLE c", "DROP TABLE"),
    ("SELECT count(*) FROM pg_trigger", "0"),
];

const RITX: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c (pid int REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE d (pid int REFERENCES p(id))", "CREATE TABLE"),
    ("BEGIN", "BEGIN"),
    ("ALTER TABLE c DISABLE TRIGGER ALL", "ALTER TABLE"),
    ("ALTER TABLE d DISABLE TRIGGER ALL", "ALTER TABLE"),
    ("INSERT INTO c VALUES (7)", "INSERT 0 1"),
    ("INSERT INTO d VALUES (8)", "INSERT 0 1"),
    ("ALTER TABLE c ENABLE TRIGGER ALL", "ALTER TABLE"),
    ("ALTER TABLE d ENABLE TRIGGER ALL", "ALTER TABLE"),
    ("CREATE TABLE side (a int)", "CREATE TABLE"),
    ("COMMIT", "COMMIT"),
    (
        "SELECT (SELECT string_agg(pid::text, ',') FROM c), (SELECT string_agg(pid::text, ',') FROM d)",
        "7|8",
    ),
    ("BEGIN", "BEGIN"),
    ("INSERT INTO c VALUES (9)", "INSERT 0 1"),
    (
        "ALTER TABLE c DISABLE TRIGGER ALL",
        "ERROR:  cannot ALTER TABLE \"c\" because it has pending trigger events",
    ),
    ("COMMIT", "ROLLBACK"),
    ("SELECT string_agg(pid::text, ',' ORDER BY pid) FROM c", "7"),
];
