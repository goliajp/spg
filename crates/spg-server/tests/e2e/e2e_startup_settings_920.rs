//! 9.2.0 — the settings a connection starts with are applied once its login
//! is verified, with that login's rights: `options`, the startup packet's
//! own parameters, and the defaults a role, a database or the server gives.
//! They were applied before, as a superuser's. The answers are PostgreSQL
//! 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_internal_settings_920::{extended, mysql_login, mysql_login_to};
use crate::e2e_mysqlwire_hex_truth_920::binary_row;
use crate::e2e_mysqlwire_query::{
    err_of, query_scalar, read_columns_eof, read_packet, write_packet,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};
use crate::e2e_scram_client::login_with;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

const ROLE: &str = "session_replication_role";

fn denied(name: &str) -> String {
    format!("42501 permission denied to set parameter \"{name}\"")
}

/// A server on both wires: a plain role, one granted SET on two parameters,
/// and a superuser; with the superuser's connection.
fn server() -> (common::ChildGuard, String, String, TcpStream) {
    server_with(&[])
}

/// [`server`], started with the `-c` settings `boot`.
fn server_with(boot: &[&str]) -> (common::ChildGuard, String, String, TcpStream) {
    let mut builder = common::ServerBuilder::new();
    for setting in boot {
        builder = builder.arg("-c").arg(*setting);
    }
    let (child, addrs) = builder
        .arg_path(&unique_dir().join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let pg = addrs.pgwire.unwrap();
    let mut s = connect(&pg);
    for sql in [
        "CREATE ROLE eve LOGIN PASSWORD 'pw'",
        "CREATE ROLE granted LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT SET ON PARAMETER session_replication_role, log_disconnections TO granted",
    ] {
        ok(&mut s, sql);
    }
    (common::ChildGuard(child), pg, addrs.mysqlwire.unwrap(), s)
}

/// `name`, as a session of `user` that asked for `params` shows it, or why
/// it was refused.
fn shown(pg: &str, user: &str, params: &[(&str, &str)], name: &str) -> Result<String, String> {
    let (mut s, raised) = login_with(pg, user, "pw", params)?;
    assert_eq!(raised, Vec::<String>::new(), "{user}: {params:?}");
    Ok(ok(&mut s, &format!("SHOW {name}")).remove(0))
}

#[test]
fn a_connection_sets_what_its_login_may() {
    let (_child, pg, _, _su) = server();
    let replica = Ok("replica".to_string());
    for options in [
        "-c session_replication_role=replica",
        "-csession_replication_role=replica",
        "--session_replication_role=replica",
        "-c SESSION_REPLICATION_ROLE=\\replica",
        "-c work_mem=9MB -c session_replication_role=replica",
    ] {
        let params = [("options", options)];
        assert_eq!(shown(&pg, "eve", &params, ROLE), Err(denied(ROLE)));
        assert_eq!(shown(&pg, "granted", &params, ROLE), replica, "{options}");
        assert_eq!(shown(&pg, "su", &params, ROLE), replica, "{options}");
    }
    let params = [(ROLE, "replica")];
    assert_eq!(shown(&pg, "eve", &params, ROLE), Err(denied(ROLE)));
    assert_eq!(shown(&pg, "granted", &params, ROLE), replica);
    assert_eq!(shown(&pg, "su", &params, ROLE), replica);
    // one only a connection's start can set
    let at_start = [("options", "-c log_disconnections=on")];
    let name = "log_disconnections";
    assert_eq!(shown(&pg, "eve", &at_start, name), Err(denied(name)));
    for user in ["granted", "su"] {
        let on = Ok("on".to_string());
        assert_eq!(shown(&pg, user, &at_start, name), on);
    }
}

#[test]
fn no_setting_only_a_superuser_may_change_is_a_plain_logins_to_ask_for() {
    let (_child, pg, _, mut su) = server();
    let names = ok(
        &mut su,
        "SELECT name FROM pg_settings WHERE context LIKE 'superuser%' ORDER BY name",
    );
    assert!(names.len() > 45, "{}", names.len());
    for name in &names {
        let option = format!("-c {name}=x");
        for params in [[("options", option.as_str())], [(name.as_str(), "x")]] {
            assert_eq!(shown(&pg, "eve", &params, name), Err(denied(name)));
        }
    }
}

#[test]
fn a_plain_login_still_sets_what_is_its_own() {
    let (_child, pg, _, _su) = server();
    for (name, value, want) in [
        ("search_path", "a,b", "a,b"),
        ("statement_timeout", "7s", "7s"),
        ("extra_float_digits", "2", "2"),
        ("client_encoding", "utf-8", "UTF8"),
        ("DateStyle", "German", "German, DMY"),
        ("application_name", "job", "job"),
        ("app.tenant", "42", "42"),
    ] {
        let options = format!("-c {name}={value}");
        for params in [[("options", options.as_str())], [(name, value)]] {
            assert_eq!(shown(&pg, "eve", &params, name), Ok(want.to_string()));
        }
    }
    let spaced = [("options", "-c search_path=a,\\ b")];
    assert_eq!(
        shown(&pg, "eve", &spaced, "search_path"),
        Ok("a, b".to_string())
    );
}

/// The settings are not looked at beside a wrong password.
#[test]
fn a_wrong_password_is_the_answer_whatever_was_asked_for() {
    let (_child, pg, _, _su) = server();
    let wrong = login_with(&pg, "eve", "no", &[]).map(|_| ());
    assert!(wrong.as_ref().is_err_and(|e| e.starts_with("28P01 ")));
    for (options, right) in [
        ("-c session_replication_role=replica", denied(ROLE)),
        (
            "-c nosuch=1",
            "42704 unrecognized configuration parameter \"nosuch\"".into(),
        ),
        (
            "-c work_mem=abc",
            "22023 invalid value for parameter \"work_mem\": \"abc\"".into(),
        ),
    ] {
        let params = [("options", options)];
        let login = |pw| login_with(&pg, "eve", pw, &params).map(|_| ());
        assert_eq!(login("no"), wrong, "{options}");
        assert_eq!(login("pw"), Err(right), "{options}");
    }
}

/// Where no password is asked a login is the role it names; one that names
/// none has the rights open mode gives.
#[test]
fn without_a_password_a_login_is_the_role_it_names() {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&unique_dir().join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(child);
    let pg = addrs.pgwire.unwrap();
    let mut s = connect(&pg);
    ok(&mut s, "CREATE ROLE eve LOGIN");
    ok(&mut s, "CREATE ROLE su SUPERUSER LOGIN");
    let params = [("options", "-c session_replication_role=replica")];
    assert_eq!(shown(&pg, "eve", &params, ROLE), Err(denied(ROLE)));
    for user in ["su", "anyone"] {
        assert_eq!(shown(&pg, user, &params, ROLE), Ok("replica".to_string()));
    }
}

/// A setting refused beside another reason to refuse the login: the other is
/// the answer, as on PostgreSQL 18.6.
#[test]
fn what_keeps_the_login_out_is_answered_before_its_settings() {
    let (_child, pg, _, mut su) = server();
    let options = ("options", "-c session_replication_role=replica");
    let login = |params: &[(&str, &str)]| login_with(&pg, "eve", "pw", params).map(|_| ());
    ok(&mut su, "ALTER ROLE eve NOLOGIN");
    let no_login = "28000 role \"eve\" is not permitted to log in".to_string();
    assert_eq!(login(&[options]), Err(no_login));
    ok(&mut su, "ALTER ROLE eve LOGIN CONNECTION LIMIT 0");
    let too_many = "53300 too many connections for role \"eve\"".to_string();
    assert_eq!(login(&[options]), Err(too_many));
    ok(&mut su, "ALTER ROLE eve CONNECTION LIMIT -1");
    let closed = "55000 database \"template0\" is not currently accepting connections";
    let params = [("database", "template0"), options];
    assert_eq!(login(&params), Err(closed.to_string()));
    assert_eq!(login(&[options]), Err(denied(ROLE)));
}

/// What a role stored for itself while it was a superuser still applies when
/// it is one no more, and it can store no other.
#[test]
fn a_role_that_was_a_superuser_keeps_what_it_stored() {
    let (_child, pg, mysql, mut su) = server();
    ok(&mut su, "CREATE ROLE was SUPERUSER LOGIN PASSWORD 'pw'");
    let (mut was, _) = login_with(&pg, "was", "pw", &[]).unwrap();
    ok(
        &mut was,
        "ALTER ROLE was SET session_replication_role = 'replica'",
    );
    ok(&mut su, "ALTER ROLE was NOSUPERUSER");
    assert_eq!(shown(&pg, "was", &[], ROLE), Ok("replica".to_string()));
    for sql in [
        "ALTER ROLE was SET session_replication_role = 'local'",
        "ALTER ROLE was IN DATABASE postgres SET session_replication_role = 'local'",
        "ALTER ROLE was RESET session_replication_role",
    ] {
        assert_eq!(q(&mut was, sql), Err(denied(ROLE)), "{sql}");
    }
    let mut m = mysql_login(&mysql, "was");
    let read = "SELECT current_setting('session_replication_role')";
    assert_eq!(query_scalar(&mut m, read), "origin");
}

/// A stored default applies whatever a PostgreSQL login may set itself; the
/// right to it is not the login's afterwards. A MySQL login is given only
/// what it may set.
#[test]
fn a_stored_default_applies_by_the_right_of_who_stored_it() {
    let (_child, pg, mysql, mut su) = server();
    let (mut eve, _) = login_with(&pg, "eve", "pw", &[]).unwrap();
    let own = "ALTER ROLE eve SET session_replication_role = 'replica'";
    assert_eq!(q(&mut eve, own), Err(denied(ROLE)));
    ok(&mut su, own);
    ok(&mut su, "ALTER ROLE ALL SET deadlock_timeout = '9s'");
    assert_eq!(shown(&pg, "eve", &[], ROLE), Ok("replica".to_string()));
    let everyones = shown(&pg, "granted", &[], "deadlock_timeout");
    assert_eq!(everyones, Ok("9s".to_string()));
    let (mut s, _) = login_with(&pg, "eve", "pw", &[]).unwrap();
    for name in [ROLE, "log_statement"] {
        let set = q(&mut s, &format!("SET {name} = DEFAULT"));
        assert_eq!(set, Err(denied(name)));
    }

    let mut m = mysql_login(&mysql, "eve");
    let read = "SELECT current_setting('session_replication_role')";
    assert_eq!(query_scalar(&mut m, read), "origin");
    let (_, _, said) = err_of(&mut m, "SET session_replication_role = 'local'");
    assert_eq!(said, &denied(ROLE)["42501 ".len()..]);
    ok(
        &mut su,
        "ALTER ROLE granted SET session_replication_role = 'replica'",
    );
    let mut m = mysql_login(&mysql, "granted");
    assert_eq!(query_scalar(&mut m, read), "replica");
}

/// A default that no longer holds warns, and the login goes on; what the
/// client asked for is still judged.
#[test]
fn a_stored_default_that_cannot_apply_warns() {
    let (_child, pg, _, mut su) = server();
    ok(
        &mut su,
        "ALTER ROLE eve SET default_text_search_config = 'nosuch'",
    );
    ok(&mut su, "ALTER ROLE eve SET statement_timeout = '7s'");
    ok(&mut su, "ALTER ROLE eve SET temp_tablespaces = 'nosuch'");
    let (mut s, raised) = login_with(&pg, "eve", "pw", &[]).unwrap();
    let warning = "22023 invalid value for parameter \"default_text_search_config\": \"nosuch\"";
    assert_eq!(raised, [warning]);
    assert_eq!(ok(&mut s, "SHOW statement_timeout"), ["7s"]);
    assert_eq!(ok(&mut s, "SHOW temp_tablespaces"), ["nosuch"]);
    let quiet = [("options", "-c client_min_messages=error")];
    let (_, raised) = login_with(&pg, "eve", "pw", &quiet).unwrap();
    assert_eq!(raised, Vec::<String>::new());
    let params = [("options", "-c log_statement=all")];
    let refused = login_with(&pg, "eve", "pw", &params).map(|_| ());
    assert_eq!(refused, Err(denied("log_statement")));
}

const LOG: &str = "log_min_duration_statement";

/// What [`server`] answers, once it gives eve's logins to the database `app`
/// a `sql_mode` and then a superuser's values of [`ROLE`] and [`LOG`].
type Stored = (common::ChildGuard, String, String, TcpStream);

fn with_app(boot: &[&str]) -> Stored {
    let mut server = server_with(boot);
    ok(&mut server.3, "CREATE DATABASE app");
    // which lets the account name it on the MySQL port
    ok(&mut server.3, "GRANT CREATE ON DATABASE app TO eve");
    server
}

fn eve_stores_a_sql_mode(pg: &str) {
    let (mut eve, _) = login_with(pg, "eve", "pw", &[]).unwrap();
    ok(&mut eve, "ALTER ROLE eve SET sql_mode = ''");
}

/// The superuser's own, on eve within `scope`.
fn a_superuser_stores(su: &mut TcpStream, scope: &str) {
    for setting in [format!("{ROLE} = 'replica'"), format!("{LOG} = '0'")] {
        ok(su, &format!("ALTER ROLE eve {scope} SET {setting}"));
    }
}

/// eve's on the role, the superuser's on the role in the database.
fn on_the_role_and_in_the_database() -> Stored {
    let mut server = with_app(&[]);
    let su = &mut server.3;
    ok(su, "ALTER ROLE eve SET application_name = 'a'");
    ok(
        su,
        "ALTER ROLE eve IN DATABASE app SET application_name = 'b'",
    );
    a_superuser_stores(su, "IN DATABASE app");
    eve_stores_a_sql_mode(&server.1);
    server
}

fn both_on_the_role() -> Stored {
    let mut server = with_app(&[]);
    eve_stores_a_sql_mode(&server.1);
    a_superuser_stores(&mut server.3, "");
    let stored = ok(&mut server.3, "SELECT setconfig FROM pg_db_role_setting");
    assert!(stored[0].starts_with("{sql_mode=,"), "{stored:?}");
    server
}

fn by_the_servers_own_settings() -> Stored {
    with_app(&[
        "sql_mode=",
        "session_replication_role=replica",
        "log_min_duration_statement=0",
    ])
}

/// `sql_mode` in the scope `whose`, which applies before eve's own.
fn beside_a_wider_scope(whose: &str) -> Stored {
    let mut server = with_app(&[]);
    let su = &mut server.3;
    ok(su, &format!("{whose} SET sql_mode = ''"));
    ok(su, &format!("{whose} SET application_name = 'first'"));
    ok(su, "ALTER ROLE eve SET application_name = 'second'");
    a_superuser_stores(su, "");
    let eves = "SELECT count(*) FROM pg_db_role_setting s JOIN pg_roles r ON r.oid = s.setrole \
                WHERE r.rolname = 'eve' AND array_to_string(s.setconfig, ',') LIKE '%sql_mode%'";
    assert_eq!(ok(su, eves), ["0"]);
    server
}

fn by_the_database() -> Stored {
    beside_a_wider_scope("ALTER DATABASE app")
}

fn by_every_role() -> Stored {
    beside_a_wider_scope("ALTER ROLE ALL")
}

/// A PostgreSQL login of eve's has the `sql_mode` and the superuser's
/// settings after it, and `application_name` tells which scope was last.
fn applied_whatever_the_dialect((_child, pg, ..): &Stored, application_name: &str) {
    let (mut s, raised) = login_with(pg, "eve", "pw", &[("database", "app")]).unwrap();
    assert_eq!(raised, Vec::<String>::new());
    for (name, value) in [
        ("sql_mode", ""),
        ("application_name", application_name),
        (ROLE, "replica"),
        (LOG, "0"),
    ] {
        let sql = format!("SHOW {name}");
        assert_eq!(ok(&mut s, &sql), [value], "{sql}");
        let by_extended = extended(&mut s, &sql, &[]);
        assert_eq!(by_extended, Ok(vec![value.to_string()]), "{sql}");
    }
}

/// A login may store a `sql_mode` for itself, and by it a PostgreSQL session
/// speaks MySQL's dialect: that takes no superuser's setting from it.
#[test]
fn a_roles_sql_mode_leaves_its_defaults_in_the_database() {
    applied_whatever_the_dialect(&on_the_role_and_in_the_database(), "b");
}

#[test]
fn a_roles_sql_mode_leaves_the_defaults_stored_after_it() {
    applied_whatever_the_dialect(&both_on_the_role(), "");
}

#[test]
fn a_servers_sql_mode_leaves_the_servers_defaults_after_it() {
    applied_whatever_the_dialect(&by_the_servers_own_settings(), "");
}

#[test]
fn a_databases_sql_mode_leaves_a_roles_defaults() {
    applied_whatever_the_dialect(&by_the_database(), "second");
}

#[test]
fn everyones_sql_mode_leaves_a_roles_defaults() {
    applied_whatever_the_dialect(&by_every_role(), "second");
}

/// The one text `sql` answers, by COM_STMT_PREPARE and COM_STMT_EXECUTE.
fn prepared_scalar(s: &mut TcpStream, sql: &str) -> String {
    send_prepare(s, sql);
    let (id, columns, _) = read_prepare_ok(s);
    assert_eq!(columns, 1, "{sql}");
    let mut execute = vec![0x17];
    execute.extend_from_slice(&id.to_le_bytes());
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    assert_eq!(read_packet(s).1, [1], "{sql}");
    read_packet(s);
    read_columns_eof(s);
    let row = read_packet(s).1;
    read_columns_eof(s);
    binary_row(&row, &[(0xfd, 0)]).remove(0).unwrap()
}

/// The same logins on the MySQL port: the `sql_mode` applies, and a
/// superuser's settings do not.
#[test]
fn a_mysql_login_is_given_only_what_it_may_set_beside_a_sql_mode() {
    for stored in [
        on_the_role_and_in_the_database,
        both_on_the_role,
        by_the_servers_own_settings,
        by_the_database,
        by_every_role,
    ] {
        let (_child, _, mysql, _su) = stored();
        let mut m = mysql_login_to(&mysql, "eve", "app");
        for (sql, value) in [
            ("SELECT database()", "app"),
            ("SELECT @@sql_mode", ""),
            (
                "SELECT current_setting('session_replication_role')",
                "origin",
            ),
            ("SELECT current_setting('log_min_duration_statement')", "-1"),
        ] {
            assert_eq!(query_scalar(&mut m, sql), value, "{sql}");
            assert_eq!(prepared_scalar(&mut m, sql), value, "{sql}");
        }
    }
}
