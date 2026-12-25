//! 9.2.0 — the settings the engine keeps for itself in a session are not
//! settings a statement can read or write. Each entry answers for one of
//! them what PostgreSQL 18.6 answers for a parameter it does not know, for
//! a superuser and for a plain role alike.

use spg_engine::{Engine, QueryResult, replaying_committed};

const NAMES: &[&str] = &[
    "__spg_current_role",
    "__spg_session_user",
    "__spg_session_authenticated",
    "__spg_login_user",
    "__spg_view_owner",
    "__spg_defining_view",
    "__spg_granting_all",
    "__spg_startup",
    "spg.trigger_definer",
    "spg.trigger_definer_diagnostic",
    "spg.database",
];

fn ask(e: &mut Engine, sql: &str) -> Result<String, String> {
    match e.execute(sql) {
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            Err(format!("{code} {msg}"))
        }
        Ok(QueryResult::Rows { rows, .. }) => Ok(rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(";")),
        Ok(_) => Ok(String::new()),
    }
}

fn ok(e: &mut Engine, sql: &str) -> String {
    ask(e, sql).unwrap_or_else(|m| panic!("{sql}: {m}"))
}

/// A session `user` logged in to with a password.
fn session(user: &str) -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE eve LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT CREATE ON SCHEMA public TO PUBLIC",
        "CREATE TABLE secret (v int)",
        "INSERT INTO secret VALUES (1)",
    ] {
        ok(&mut e, sql);
    }
    e.set_session_user(user);
    e.set_session_authenticated();
    e
}

fn who(e: &mut Engine) -> String {
    ok(
        e,
        "SELECT current_user || '/' || session_user || '/' || current_database()",
    )
}

/// `sql` with `$n` for each internal name is refused, and moves nobody.
fn refused(sql: &str) {
    refused_of(NAMES, sql);
}

fn refused_of(names: &[&str], sql: &str) {
    for user in ["eve", "su"] {
        let mut e = session(user);
        ok(
            &mut e,
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        );
        let before = who(&mut e);
        for name in names {
            let sql = sql.replace("$n", name);
            let err = ask(&mut e, &sql).expect_err(&sql);
            assert!(
                err.starts_with("42704") && err.contains(&unknown(name)),
                "{user}: {sql}: {err}"
            );
            assert_eq!(who(&mut e), before, "{user}: {sql}");
        }
    }
}

fn unknown(name: &str) -> String {
    format!("unrecognized configuration parameter \"{name}\"")
}

#[test]
fn set_refuses_an_internal_name() {
    refused("SET $n = 'su'");
    refused("SET SESSION $n TO 'su'");
    refused("SET LOCAL $n = 'su'");
    refused("SET $n = DEFAULT");
    refused("SET /* c */ $n = su");
    refused("SET \"$n\" = 'su'");
}

#[test]
fn an_internal_name_is_refused_in_any_spelling() {
    let mut e = session("eve");
    for name in [
        "__SPG_CURRENT_ROLE",
        "\"__SPG_current_role\"",
        "U&\"\\005f_spg_current_role\"",
        "/* a */ __spg_current_role /* b */",
    ] {
        let sql = format!("SET {name} = 'su'");
        let err = ask(&mut e, &sql).expect_err(&sql);
        assert!(err.contains(&unknown("__spg_current_role")), "{sql}: {err}");
    }
    let err = ask(&mut e, "SET SPG.Database = 'x'").unwrap_err();
    assert!(err.contains(&unknown("spg.database")), "{err}");
    assert!(who(&mut e).starts_with("eve/eve/"));
}

#[test]
fn reset_refuses_an_internal_name() {
    refused("RESET $n");
}

#[test]
fn set_config_refuses_an_internal_name() {
    refused("SELECT set_config('$n', 'su', false)");
    refused("SELECT set_config('$n', 'su', true)");
}

#[test]
fn set_config_to_null_refuses_an_internal_name() {
    refused("SELECT set_config('$n', NULL, false)");
    refused("SELECT set_config('$n', NULL, true)");
}

#[test]
fn a_body_refuses_an_internal_name() {
    refused("DO $$ BEGIN SET $n = 'su'; END $$");
    refused("DO $$ BEGIN PERFORM set_config('$n', 'su', false); END $$");
    refused("DO $$ BEGIN EXECUTE 'SET LOCAL $n = ''su'''; END $$");
}

#[test]
fn a_routine_takes_no_internal_name() {
    // these forms read a dotted name by its last part
    let names: Vec<&str> = (NAMES.iter().copied())
        .filter(|n| !n.contains('.'))
        .collect();
    refused_of(
        &names,
        "CREATE FUNCTION g() RETURNS int LANGUAGE sql SET $n = 'su' AS 'SELECT 1'",
    );
    refused_of(&names, "ALTER FUNCTION f() SET $n = 'su'");
    refused_of(&names, "ALTER FUNCTION f() SET $n FROM CURRENT");
}

#[test]
fn show_and_current_setting_do_not_know_an_internal_name() {
    refused("SHOW $n");
    refused("SELECT current_setting('$n')");
    for user in ["eve", "su"] {
        let mut e = session(user);
        for name in NAMES {
            let null = format!("SELECT current_setting('{name}', true) IS NULL");
            assert_eq!(ok(&mut e, &null), "true", "{name}");
        }
    }
}

#[test]
fn no_listing_shows_an_internal_name() {
    for user in ["eve", "su"] {
        let mut e = session(user);
        ok(&mut e, "SET ROLE eve");
        let listed = ok(&mut e, "SELECT name FROM pg_settings");
        assert!(listed.contains("work_mem") && !listed.contains("spg"));
        let shown = ok(&mut e, "SHOW ALL");
        assert!(shown.contains("work_mem") && !shown.contains("spg"));
        let shown = ok(&mut e, "SHOW VARIABLES");
        assert!(shown.contains("sql_mode") && !shown.contains("spg"));
    }
}

#[test]
fn a_role_or_a_database_keeps_no_internal_name() {
    let mut e = session("su");
    for name in NAMES.iter().filter(|n| !n.contains('.')) {
        for sql in [
            format!("ALTER ROLE eve SET {name} = 'su'"),
            format!("ALTER ROLE ALL SET {name} = 'su'"),
            format!("ALTER DATABASE spg SET {name} = 'su'"),
            format!("ALTER SYSTEM SET {name} = 'su'"),
        ] {
            let err = ask(&mut e, &sql).expect_err(&sql);
            assert!(err.contains(&unknown(name)), "{sql}: {err}");
        }
    }
    assert_eq!(ok(&mut e, "SELECT count(*) FROM pg_db_role_setting"), "0");
    let mut e = session("eve");
    let err = ask(&mut e, "ALTER ROLE eve SET __spg_current_role = 'su'").unwrap_err();
    assert!(err.contains(&unknown("__spg_current_role")), "{err}");
}

/// Why each default a login of `role` was not given was left out.
fn left_out(e: &mut Engine, role: &str) -> Vec<String> {
    (e.apply_defaults(&[], "spg", role).iter())
        .map(|err| {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(err);
            format!("{code} {msg}")
        })
        .collect()
}

/// The code of a default left out is the one `SET` answers with, 55P02 here;
/// the value of `temp_tablespaces` is kept though no tablespace has the name.
#[test]
fn a_default_left_out_keeps_the_code_set_answers_with() {
    let mut catalog = session("eve").catalog().clone();
    for (name, value) in [
        ("log_connections", "on"),
        ("temp_tablespaces", "nosuch"),
        ("work_mem", "abc"),
    ] {
        catalog.set_db_role_setting("", "eve", name, Some(value));
    }
    let mut e = Engine::restore(catalog);
    e.set_session_user("eve");
    e.set_session_authenticated();
    assert_eq!(
        left_out(&mut e, "eve"),
        [
            "55P02 parameter \"log_connections\" cannot be set after connection start",
            "22023 invalid value for parameter \"work_mem\": \"abc\"",
        ]
    );
    assert_eq!(ok(&mut e, "SHOW temp_tablespaces"), "nosuch");
    let set = ask(&mut e, "SET temp_tablespaces = 'nosuch'").unwrap_err();
    assert_eq!(set, "42704 tablespace \"nosuch\" does not exist");
}

/// In a program's own session a stored `sql_mode` does not decide what the
/// defaults after it may set; a MySQL session's own rights do.
#[test]
fn a_stored_sql_mode_changes_no_right_of_the_defaults_after_it() {
    for (mysql, want) in [(false, "replica"), (true, "origin")] {
        let mut e = session("su");
        ok(&mut e, "ALTER ROLE eve SET sql_mode = ''");
        ok(
            &mut e,
            "ALTER ROLE eve SET session_replication_role = 'replica'",
        );
        let stored = ok(&mut e, "SELECT setconfig FROM pg_db_role_setting");
        assert_eq!(stored, "{sql_mode=,session_replication_role=replica}");
        e.set_session_user("eve");
        e.set_session_authenticated();
        e.set_mysql_dialect(mysql);
        e.apply_db_role_settings("spg", "eve");
        assert_eq!(ok(&mut e, "SHOW sql_mode"), "");
        assert_eq!(ok(&mut e, "SHOW session_replication_role"), want);
    }
}

/// A catalog written before these names were refused may hold them.
#[test]
fn a_stored_internal_name_is_neither_applied_nor_shown() {
    let mut e = Engine::new();
    replaying_committed(|| {
        for sql in [
            "CREATE ROLE eve LOGIN PASSWORD 'pw'",
            "ALTER ROLE eve SET __spg_current_role = 'postgres'",
            "ALTER ROLE eve SET work_mem = '7MB'",
            "ALTER ROLE ALL SET __spg_current_role = 'postgres'",
            "CREATE FUNCTION g() RETURNS text LANGUAGE sql \
             SET __spg_current_role = 'postgres' AS 'SELECT current_user::text'",
        ] {
            ok(&mut e, sql);
        }
    });
    e.set_session_user("eve");
    e.set_session_authenticated();
    let left_out = left_out(&mut e, "eve");
    let why = format!("42704 {}", unknown("__spg_current_role"));
    assert_eq!(left_out, [why.clone(), why]);
    assert!(who(&mut e).starts_with("eve/eve/"));
    assert_eq!(ok(&mut e, "SHOW work_mem"), "7MB");
    assert_eq!(
        ok(&mut e, "SELECT setconfig FROM pg_db_role_setting"),
        "{work_mem=7MB}"
    );
    assert_eq!(
        ok(
            &mut e,
            "SELECT rolconfig FROM pg_roles WHERE rolname = 'eve'"
        ),
        "{work_mem=7MB}"
    );
    assert_eq!(
        ok(
            &mut e,
            "SELECT proconfig IS NULL FROM pg_proc WHERE proname = 'g'"
        ),
        "true"
    );
    let def = ok(&mut e, "SELECT pg_get_functiondef('g'::regproc)");
    assert!(def.contains("CREATE") && !def.contains("__spg"), "{def}");
    let err = ask(&mut e, "SELECT g()").unwrap_err();
    assert!(err.contains(&unknown("__spg_current_role")), "{err}");
}

#[test]
fn a_mysql_session_does_not_know_an_internal_name() {
    for user in ["eve", "su"] {
        let mut e = session(user);
        e.set_mysql_dialect(true);
        let before = who(&mut e);
        for name in ["__spg_current_role", "__spg_session_user"] {
            for sql in [
                format!("SET {name} = 'su'"),
                format!("SET SESSION {name} = 'su'"),
                format!("SET @@{name} = 'su'"),
                format!("SET @@session.{name} = 'su'"),
                format!("SET @@global.{name} = 'su'"),
                format!("SET `{name}` = 'su'"),
                format!("SET @a = 1, {name} = 'su'"),
                format!("SET sql_mode = '', {name} = 'su'"),
                format!("SET @x = @@{name}"),
                format!("SELECT @@{name}"),
                format!("SELECT @@session.{name}"),
            ] {
                let err = ask(&mut e, &sql).expect_err(&sql);
                let want = format!("Unknown system variable '{name}'");
                assert!(err.contains(&want), "{sql}: {err}");
                assert_eq!(who(&mut e), before, "{sql}");
            }
            // a user variable is a name of the client's own
            ok(&mut e, &format!("SET @{name} = 'mine'"));
            assert_eq!(ok(&mut e, &format!("SELECT @{name}")), "mine");
            assert_eq!(who(&mut e), before);
        }
    }
}

#[test]
fn the_engines_own_statements_still_change_who_a_session_is() {
    let mut e = session("su");
    let start = who(&mut e);
    ok(&mut e, "SET ROLE eve");
    assert!(who(&mut e).starts_with("eve/su/"));
    ok(&mut e, "RESET ALL");
    assert!(who(&mut e).starts_with("eve/su/"));
    ok(&mut e, "RESET ROLE");
    ok(&mut e, "BEGIN");
    ok(&mut e, "SET LOCAL SESSION AUTHORIZATION eve");
    assert!(who(&mut e).starts_with("eve/eve/"));
    ok(&mut e, "ROLLBACK");
    assert_eq!(who(&mut e), start);
    ok(&mut e, "SET SESSION AUTHORIZATION eve");
    assert!(who(&mut e).starts_with("eve/eve/"));
    ok(&mut e, "DISCARD ALL");
    assert_eq!(who(&mut e), start);
}

#[test]
fn a_name_of_the_clients_own_is_still_a_setting() {
    let mut e = session("eve");
    for name in ["app.tenant", "spg.tenant", "__spg_x.y"] {
        ok(&mut e, &format!("SET {name} = '42'"));
        assert_eq!(ok(&mut e, &format!("SHOW {name}")), "42");
        assert_eq!(
            ok(&mut e, &format!("SELECT current_setting('{name}')")),
            "42"
        );
    }
}

/// A program the engine is embedded in names its database with a SET, and
/// a log it wrote holds the statement.
#[test]
fn a_host_and_a_log_still_name_the_database() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE DATABASE x1");
    ok(&mut e, "SET spg.database = 'x1'");
    assert_eq!(ok(&mut e, "SELECT current_database()"), "x1");
    assert_eq!(ok(&mut e, "SHOW spg.database"), "x1");
    let err = ask(&mut e, "SET __spg_current_role = 'x'").unwrap_err();
    assert!(err.contains(&unknown("__spg_current_role")), "{err}");

    // a server's engine has no such program, and its handles know it
    e.set_serves_clients();
    e.detach_world();
    let mut client = e.connect();
    let said = client.enter_read().execute("SET spg.database = 'x1'");
    let (code, _) = spg_engine::sqlstate::error_to_wire(&said.unwrap_err());
    assert_eq!(code, "42704");

    let mut e = session("su");
    replaying_committed(|| {
        ok(
            &mut e,
            "DO $$ BEGIN SET LOCAL __spg_current_role = 'eve'; \
                    PERFORM current_setting('__spg_current_role'); \
                    SET spg.database = 'x1'; END $$",
        );
    });
    assert_eq!(ok(&mut e, "SELECT current_database()"), "x1");
}
