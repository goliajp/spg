//! 9.2.0 — a role that is not a superuser may not call the built-in
//! functions PostgreSQL 18.6 takes EXECUTE from PUBLIC on (`pg_switch_wal`,
//! `pg_reload_conf`, `pg_read_file`, the `pg_stat_reset` family, …), wherever
//! the call stands: a SELECT, VALUES, UPDATE, a CTE, a function body, a DO
//! block, a view, a prepared statement, FROM. Any role could call them.
//! `pg_monitor` may call the ones PostgreSQL grants it.

use spg_engine::Engine;

/// The SQLSTATE and message of the error `sql` draws, or "ok".
fn outcome(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(_) => String::from("ok"),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("{code} {}", msg.lines().next().unwrap_or_default())
        }
    }
}

fn denied(f: &str) -> String {
    format!("42501 permission denied for function {f}")
}

#[test]
fn a_plain_role_may_not_call_what_pg_takes_from_public() {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE plain LOGIN",
        "CREATE TABLE fx (t text)",
        "GRANT ALL ON fx TO plain",
        "CREATE FUNCTION sw() RETURNS text LANGUAGE plpgsql \
         AS $$ BEGIN RETURN pg_switch_wal()::text; END $$",
        "CREATE VIEW vsw AS SELECT pg_reload_conf() AS r",
        "GRANT SELECT ON vsw TO plain",
        "CREATE VIEW vw AS SELECT count(*) AS n FROM pg_ls_waldir()",
        "GRANT SELECT ON vw TO plain",
        "CREATE ROLE mon LOGIN",
        "GRANT pg_monitor TO mon",
        "SET ROLE plain",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    // each answer is PostgreSQL 18.6's for the same statement and role
    for (sql, f) in [
        ("SELECT pg_config()", "pg_config"),
        ("SELECT pg_hba_file_rules()", "pg_hba_file_rules"),
        ("SELECT pg_switch_wal() IS NOT NULL", "pg_switch_wal"),
        ("SELECT pg_reload_conf()", "pg_reload_conf"),
        ("SELECT pg_rotate_logfile()", "pg_rotate_logfile"),
        (
            "SELECT pg_read_file('postgresql.conf') IS NOT NULL",
            "pg_read_file",
        ),
        ("SELECT pg_ls_dir('.') IS NOT NULL", "pg_ls_dir"),
        ("SELECT pg_stat_file('.') IS NOT NULL", "pg_stat_file"),
        ("SELECT pg_current_logfile()", "pg_current_logfile"),
        (
            "SELECT pg_create_restore_point('x') IS NOT NULL",
            "pg_create_restore_point",
        ),
        ("SELECT pg_backup_start('x') IS NOT NULL", "pg_backup_start"),
        ("SELECT pg_promote()", "pg_promote"),
        ("SELECT count(*) FROM pg_ls_waldir()", "pg_ls_waldir"),
        (
            "INSERT INTO fx VALUES (pg_reload_conf()::text)",
            "pg_reload_conf",
        ),
        (
            "INSERT INTO fx SELECT pg_reload_conf()::text",
            "pg_reload_conf",
        ),
        ("UPDATE fx SET t = pg_reload_conf()::text", "pg_reload_conf"),
        (
            "WITH c AS (SELECT pg_reload_conf() r) SELECT r FROM c",
            "pg_reload_conf",
        ),
        ("SELECT sw() IS NOT NULL", "pg_switch_wal"),
        (
            "DO $$ BEGIN PERFORM pg_reload_conf(); END $$",
            "pg_reload_conf",
        ),
        ("SELECT r FROM vsw", "pg_reload_conf"),
        ("SELECT n >= 0 FROM vw", "pg_ls_waldir"),
        ("SELECT pg_catalog.pg_reload_conf()", "pg_reload_conf"),
    ] {
        assert_eq!(outcome(&mut e, sql), denied(f), "{sql}");
    }
    e.execute("PREPARE p AS SELECT pg_reload_conf()").unwrap();
    assert_eq!(outcome(&mut e, "EXECUTE p"), denied("pg_reload_conf"));
    e.execute("RESET ROLE").unwrap();
    e.execute("SET ROLE mon").unwrap();
    assert_eq!(
        outcome(&mut e, "SELECT count(*) >= 0 FROM pg_ls_waldir()"),
        "ok"
    );
    assert_eq!(outcome(&mut e, "SELECT pg_current_logfile() IS NULL"), "ok");
    assert_eq!(
        outcome(&mut e, "SELECT pg_reload_conf()"),
        denied("pg_reload_conf")
    );
    e.execute("RESET ROLE").unwrap();
    assert_eq!(outcome(&mut e, "SELECT pg_reload_conf()"), "ok");
}
