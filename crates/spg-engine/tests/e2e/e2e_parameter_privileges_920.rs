//! 9.2.0 — a parameter only a superuser may set takes a superuser or SET
//! on it, on every way of changing one (SET, SET LOCAL, `set_config`,
//! RESET, ALTER ROLE … SET), and ALTER SYSTEM takes ALTER SYSTEM on it.
//! A role could set any of them, and `GRANT … ON PARAMETER` did nothing.
//! A backend-level parameter cannot be set once the session is up. Every
//! expected value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("{sql}: {other:?}"),
    }
}

/// The SQLSTATE and first line of the error `sql` draws.
fn refusal(e: &mut Engine, sql: &str) -> (String, String) {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    (
        code.into_owned(),
        msg.lines().next().unwrap_or("").to_owned(),
    )
}

fn denied(name: &str) -> (String, String) {
    (
        "42501".to_owned(),
        format!("permission denied to set parameter \"{name}\""),
    )
}

#[test]
fn a_role_sets_only_what_it_may() {
    let mut e = Engine::new();
    e.execute("CREATE ROLE bob").unwrap();
    e.execute("SET ROLE bob").unwrap();
    for sql in [
        "SET log_statement = 'all'",
        "SELECT set_config('log_statement', 'all', false)",
        "RESET log_statement",
        "ALTER ROLE bob SET log_statement = 'all'",
    ] {
        assert_eq!(refusal(&mut e, sql), denied("log_statement"), "{sql}");
    }
    assert_eq!(
        refusal(&mut e, "SET lc_messages = 'C'"),
        denied("lc_messages")
    );
    e.execute("BEGIN").unwrap();
    assert_eq!(
        refusal(&mut e, "SET LOCAL log_statement = 'all'"),
        denied("log_statement")
    );
    e.execute("ROLLBACK").unwrap();
    assert_eq!(
        refusal(&mut e, "ALTER SYSTEM SET work_mem = '9MB'"),
        denied("work_mem")
    );
    for name in ["log_connections", "ignore_system_indexes"] {
        assert_eq!(
            refusal(&mut e, &format!("SET {name} = on")),
            (
                "55P02".to_owned(),
                format!("parameter \"{name}\" cannot be set after connection start")
            )
        );
    }
    assert_eq!(
        one(&mut e, "SELECT set_config('work_mem', '9MB', false)"),
        "9MB"
    );
    e.execute("ALTER ROLE bob SET work_mem = '9MB'").unwrap();
    e.execute("RESET ROLE").unwrap();

    e.execute("GRANT SET ON PARAMETER log_statement TO bob")
        .unwrap();
    e.execute("GRANT ALTER SYSTEM ON PARAMETER work_mem TO bob")
        .unwrap();
    e.execute("SET ROLE bob").unwrap();
    e.execute("SET log_statement = 'all'").unwrap();
    assert_eq!(one(&mut e, "SHOW log_statement"), "all");
    assert_eq!(
        one(&mut e, "SELECT set_config('log_statement', 'ddl', false)"),
        "ddl"
    );
    e.execute("ALTER ROLE bob SET log_statement = 'all'")
        .unwrap();
    e.execute("ALTER SYSTEM SET work_mem = '9MB'").unwrap();
    assert_eq!(
        one(
            &mut e,
            "SELECT has_parameter_privilege('log_min_messages', 'SET'), \
             has_parameter_privilege('log_statement', 'SET'), \
             has_parameter_privilege('work_mem', 'SET')"
        ),
        "false|true|false"
    );
}

#[test]
fn grants_on_parameters_are_kept() {
    let mut e = Engine::new();
    e.execute("CREATE ROLE bob").unwrap();
    e.execute("GRANT SET ON PARAMETER work_mem TO bob").unwrap();
    e.execute("GRANT SET, ALTER SYSTEM ON PARAMETER log_min_messages, Statement_Timeout TO bob")
        .unwrap();
    e.execute("GRANT ALL ON PARAMETER search_path TO PUBLIC")
        .unwrap();
    e.execute("GRANT SET ON PARAMETER myext.thing TO bob")
        .unwrap();
    assert_eq!(
        refusal(&mut e, "GRANT SET ON PARAMETER nosuch_param TO bob"),
        (
            "42704".to_owned(),
            "unrecognized configuration parameter \"nosuch_param\"".to_owned()
        )
    );
    assert_eq!(
        refusal(&mut e, "GRANT USAGE ON PARAMETER work_mem TO bob").1,
        "invalid privilege type USAGE for parameter"
    );
    let acl = "SELECT parname, paracl FROM pg_parameter_acl ORDER BY parname";
    assert_eq!(
        one(&mut e, acl),
        "log_min_messages|{postgres=sA/postgres,bob=sA/postgres}\n\
         myext.thing|{postgres=sA/postgres,bob=s/postgres}\n\
         search_path|{postgres=sA/postgres,=sA/postgres}\n\
         statement_timeout|{postgres=sA/postgres,bob=sA/postgres}\n\
         work_mem|{postgres=sA/postgres,bob=s/postgres}"
    );
    // back to the default, the row goes
    e.execute("REVOKE SET ON PARAMETER work_mem FROM bob")
        .unwrap();
    e.execute("REVOKE ALL ON PARAMETER search_path FROM PUBLIC")
        .unwrap();
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(parname, ',' ORDER BY parname) FROM pg_parameter_acl"
        ),
        "log_min_messages,myext.thing,statement_timeout"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT has_parameter_privilege('bob', 'work_mem', 'SET'), \
             has_parameter_privilege('bob', 'Work_Mem', 'SET'), \
             has_parameter_privilege('bob', 'log_min_messages', 'SET, ALTER SYSTEM'), \
             has_parameter_privilege('bob', 'myext.thing', 'ALTER SYSTEM'), \
             has_parameter_privilege('postgres', 'nosuch_param', 'SET'), \
             has_parameter_privilege('public', 'statement_timeout', 'SET')"
        ),
        "false|false|true|false|true|false"
    );
    assert_eq!(
        refusal(
            &mut e,
            "SELECT has_parameter_privilege('work_mem', 'USAGE')"
        )
        .1,
        "unrecognized privilege type: \"USAGE\""
    );
    assert_eq!(
        refusal(
            &mut e,
            "SELECT has_parameter_privilege('nobody', 'work_mem', 'SET')"
        )
        .1,
        "role \"nobody\" does not exist"
    );
}

/// A role passes on only what it holds WITH GRANT OPTION, in its own name;
/// a role named in a parameter's list cannot be dropped.
#[test]
fn grant_option_and_drop_role() {
    let mut e = Engine::new();
    e.execute("CREATE ROLE bob").unwrap();
    e.execute("GRANT SET ON PARAMETER log_statement TO bob WITH GRANT OPTION")
        .unwrap();
    e.execute("SET ROLE bob").unwrap();
    assert_eq!(
        refusal(&mut e, "GRANT SET ON PARAMETER work_mem TO bob"),
        (
            "42501".to_owned(),
            "permission denied for parameter work_mem".to_owned()
        )
    );
    e.execute("GRANT SET ON PARAMETER log_statement TO PUBLIC")
        .unwrap();
    let _ = e.take_notices();
    e.execute("GRANT ALTER SYSTEM ON PARAMETER log_statement TO PUBLIC")
        .unwrap();
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        ["no privileges were granted for \"log_statement\""]
    );
    e.execute("RESET ROLE").unwrap();
    assert_eq!(
        one(&mut e, "SELECT paracl FROM pg_parameter_acl"),
        "{postgres=sA/postgres,bob=s*/postgres,=s/bob}"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT has_parameter_privilege(0::oid, 'log_statement', 'SET'), \
             has_parameter_privilege('bob', 'log_statement', 'SET WITH GRANT OPTION')"
        ),
        "true|true"
    );
    e.execute("GRANT SET ON PARAMETER shared_buffers TO bob")
        .unwrap();
    let err = e.execute("DROP ROLE bob").unwrap_err();
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    assert_eq!(code, "2BP01");
    for line in [
        "privileges for parameter log_statement",
        "privileges for parameter shared_buffers",
    ] {
        assert!(msg.contains(line), "{line}\n{msg}");
    }
}

/// ALTER SYSTEM takes a parameter a restart or reload reads; RESET of a
/// name nothing knows is refused.
#[test]
fn alter_system_and_reset_by_context() {
    let mut e = Engine::new();
    e.execute("ALTER SYSTEM SET shared_buffers = '256MB'")
        .unwrap();
    e.execute("ALTER SYSTEM SET log_connections = on").unwrap();
    assert_eq!(
        refusal(&mut e, "ALTER SYSTEM SET server_version = '1'"),
        (
            "55P02".to_owned(),
            "parameter \"server_version\" cannot be changed".to_owned()
        )
    );
    assert_eq!(
        refusal(&mut e, "RESET nosuch_param"),
        (
            "42704".to_owned(),
            "unrecognized configuration parameter \"nosuch_param\"".to_owned()
        )
    );
    assert_eq!(
        refusal(&mut e, "SET shared_buffers = '1GB'"),
        (
            "55P02".to_owned(),
            "parameter \"shared_buffers\" cannot be changed without restarting the server"
                .to_owned()
        )
    );
}

/// A grant without its option passes nothing on; any superuser holds both
/// on any name; SET LOCAL outside a block warns before it is refused.
#[test]
fn grant_option_superusers_and_the_set_local_warning() {
    let mut e = Engine::new();
    e.execute("CREATE ROLE bob").unwrap();
    e.execute("CREATE ROLE admin SUPERUSER").unwrap();
    e.execute("GRANT SET ON PARAMETER myext.thing TO bob")
        .unwrap();
    assert_eq!(
        one(
            &mut e,
            "SELECT has_parameter_privilege('bob', 'myext.thing', 'SET WITH GRANT OPTION'), \
             has_parameter_privilege('bob', 'myext.thing', 'SET'), \
             has_parameter_privilege('admin', 'work_mem', 'SET'), \
             has_parameter_privilege('admin', 'nosuch_param', 'ALTER SYSTEM')"
        ),
        "false|true|true|true"
    );
    e.execute("SET ROLE bob").unwrap();
    let _ = e.take_notices();
    assert_eq!(
        refusal(&mut e, "SET LOCAL log_statement = 'all'"),
        denied("log_statement")
    );
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        ["SET LOCAL can only be used in transaction blocks"]
    );
}
