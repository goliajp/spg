//! 9.2.0 — over the wire no session reads or writes the settings the engine
//! keeps for itself: not by the simple or the extended protocol, the startup
//! packet or its `options`, the server's `-c`, or a MySQL connection. The
//! refusals are PostgreSQL 18.6's and MySQL 9.7.2's for a name they do not
//! know.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_mysqlwire_query::{err_of, exec_ok, query_rows, query_scalar};
use crate::e2e_pg_extended::{send_bind_text, send_execute, send_parse, send_sync};
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, msg, ok, q, read_reply, unique_dir};

const NAMES: &[&str] = &[
    "__spg_current_role",
    "__spg_session_user",
    "__spg_session_authenticated",
    "__spg_login_user",
    "spg.trigger_definer",
    "spg.database",
];

const WHO: &str = "SELECT current_user || '/' || session_user || '/' || current_database()";

/// A server on both wires with a plain account and a superuser.
fn server() -> (common::ChildGuard, String, String) {
    server_with(&[])
}

/// [`server`], started with the `-c` settings `boot`.
fn server_with(boot: &[&str]) -> (common::ChildGuard, String, String) {
    let dir = unique_dir();
    let mut builder = common::ServerBuilder::new();
    for setting in boot {
        builder = builder.arg("-c").arg(*setting);
    }
    let (child, addrs) = builder
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let pg = addrs.pgwire.unwrap();
    let mut s = connect(&pg);
    for sql in [
        "CREATE TABLE secret (v int)",
        "INSERT INTO secret VALUES (1)",
        "CREATE ROLE eve LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
    ] {
        ok(&mut s, sql);
    }
    (common::ChildGuard(child), pg, addrs.mysqlwire.unwrap())
}

fn unknown(name: &str) -> String {
    format!("42704 unrecognized configuration parameter \"{name}\"")
}

/// The same statement by Parse, Bind and Execute.
pub(crate) fn extended(
    s: &mut TcpStream,
    sql: &str,
    params: &[&str],
) -> Result<Vec<String>, String> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", params);
    send_execute(s, "");
    send_sync(s);
    read_reply(s).map_err(|(e, _)| e)
}

#[test]
fn neither_protocol_sets_or_reads_an_internal_name() {
    let (_child, pg, _) = server();
    for user in ["eve", "su"] {
        let mut s = scram_login(&pg, user, "pw");
        let before = ok(&mut s, WHO);
        assert!(before[0].starts_with(&format!("{user}/{user}/")));
        for name in NAMES {
            let want = Err(unknown(name));
            for sql in [
                format!("SET {name} = 'su'"),
                format!("SET SESSION {name} = 'su'"),
                format!("RESET {name}"),
                format!("SHOW {name}"),
                format!("SELECT set_config('{name}', 'su', false)"),
                format!("SELECT current_setting('{name}')"),
            ] {
                assert_eq!(q(&mut s, &sql), want, "{user}: {sql}");
                assert_eq!(extended(&mut s, &sql, &[]), want, "{user}: {sql}");
            }
            let set = extended(&mut s, "SELECT set_config($1, $2, false)", &[name, "su"]);
            assert_eq!(set, want, "{user}: {name}");
            let read = extended(&mut s, "SELECT current_setting($1)", &[name]);
            assert_eq!(read, want, "{user}: {name}");
            // one statement of several, a comment ahead, in a block
            let several = format!("/* c */ BEGIN; SET LOCAL {name} = 'su'; COMMIT");
            assert_eq!(q(&mut s, &several), want, "{user}: {several}");
            ok(&mut s, "ROLLBACK");
            assert_eq!(ok(&mut s, WHO), before, "{user}: {name}");
        }
        if user == "eve" {
            let denied = q(&mut s, "UPDATE secret SET v = 2").unwrap_err();
            assert_eq!(denied, "42501 permission denied for table secret");
        }
    }
}

/// A stored `sql_mode` gives a PostgreSQL session MySQL's dialect, not
/// MySQL's refusals.
#[test]
fn a_postgresql_session_with_a_sql_mode_is_refused_in_its_own_words() {
    let (_child, pg, _) = server();
    let mut s = scram_login(&pg, "eve", "pw");
    ok(&mut s, "ALTER ROLE eve SET sql_mode = ''");
    let mut s = scram_login(&pg, "eve", "pw");
    assert_eq!(ok(&mut s, "SHOW sql_mode"), [""]);
    for name in NAMES {
        let want = Err(unknown(name));
        for sql in [
            format!("SET {name} = 'su'"),
            format!("RESET {name}"),
            format!("SHOW {name}"),
            format!("SELECT set_config('{name}', 'su', false)"),
        ] {
            assert_eq!(q(&mut s, &sql), want, "{sql}");
            assert_eq!(extended(&mut s, &sql, &[]), want, "{sql}");
        }
    }
}

/// Names a `SET` would read as `SET ROLE su`, were they put into its text.
const ROLE_AS_A_NAME: &[&str] = &[
    "role su --.x",
    "role 'su' --.x",
    "role su /*.*/ --",
    "role su; --.x",
    "role su --.x\n--",
    "role\nsu\n--.x",
    "session authorization su --.x",
];

/// `user` is no more than itself after a login.
fn is_only(pg: &str, user: &str, what: &str) {
    let mut s = scram_login(pg, user, "pw");
    let who = ok(&mut s, WHO);
    assert!(
        who[0].starts_with(&format!("{user}/{user}/")),
        "{what}: {who:?}"
    );
    let write = q(&mut s, "UPDATE secret SET v = 2");
    let denied = Err("42501 permission denied for table secret".to_string());
    assert_eq!(write, denied, "{what}");
}

#[test]
fn a_stored_name_is_not_read_as_a_statement() {
    let (_child, pg, mysql) = server();
    for name in ROLE_AS_A_NAME {
        let mut s = scram_login(&pg, "eve", "pw");
        ok(&mut s, &format!("ALTER ROLE eve SET \"{name}\" = '1'"));
        is_only(&pg, "eve", name);
        let mut m = mysql_login(&mysql, "eve");
        assert_eq!(query_scalar(&mut m, "SELECT current_user()"), "eve");
        ok(&mut s, "ALTER ROLE eve RESET ALL");
    }
}

#[test]
fn a_servers_setting_is_not_read_as_a_statement() {
    // a `-` in a `-c` name is taken for `_`, so the comment ends in the value
    for setting in ["role su /*.x=*/ --", "role\nsu /*.x=*/ --"] {
        let (_child, pg, _) = server_with(&[setting]);
        is_only(&pg, "eve", setting);
    }
}

/// The value too is what was stored, whatever is in it.
#[test]
fn a_stored_value_is_applied_as_it_is() {
    let (_child, pg, _) = server_with(&["app.b=it's"]);
    let mut s = scram_login(&pg, "eve", "pw");
    ok(&mut s, "ALTER ROLE eve SET \"app.a\" = 'it''s; --'");
    ok(&mut s, "ALTER ROLE eve SET search_path = app, public");
    let mut s = scram_login(&pg, "eve", "pw");
    assert_eq!(ok(&mut s, "SHOW app.a"), ["it's; --"]);
    assert_eq!(ok(&mut s, "SHOW app.b"), ["it's"]);
    assert_eq!(ok(&mut s, "SHOW search_path"), ["app, public"]);
}

/// What `user`, asking for `params`, is told: nothing, or its FATAL.
fn startup(addr: &str, user: &str, params: &[(&str, &str)]) -> Result<TcpStream, String> {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(format!("user\0{user}\0").as_bytes());
    for (k, v) in params {
        body.extend_from_slice(format!("{k}\0{v}\0").as_bytes());
    }
    body.push(0);
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    loop {
        match msg(&mut s) {
            (b'Z', _) => return Ok(s),
            (b'E', body) => return Err(String::from_utf8_lossy(&body).replace('\0', " ")),
            _ => {}
        }
    }
}

#[test]
fn a_connection_does_not_start_with_an_internal_name() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .env("POSTGRES_DB", "app")
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(child);
    let pg = addrs.pgwire.unwrap();
    let mut s = startup(&pg, "admin", &[("database", "app")]).unwrap();
    ok(&mut s, ITS_DATABASE);
    ok(&mut s, STAMP);
    ok(&mut s, "CREATE VIEW stamping AS SELECT 'x'::text AS v");
    ok(
        &mut s,
        "CREATE TRIGGER stamp INSTEAD OF INSERT ON stamping FOR EACH ROW EXECUTE FUNCTION stamp()",
    );
    // `admin` is the name an engine nobody logged in to goes by
    for user in ["anyone", "admin"] {
        for name in NAMES {
            let options = format!("-c {name}=su");
            for params in [[(*name, "su")], [("options", options.as_str())]] {
                let err = startup(&pg, user, &params).map(|_| ()).expect_err(name);
                assert!(err.contains("FATAL") && err.contains("42704"), "{err}");
                let text = format!("unrecognized configuration parameter \"{name}\"");
                assert!(err.contains(&text), "{err}");
            }
        }
        let params = [("database", "app"), ("options", "-c app.tenant=42")];
        let mut s = startup(&pg, user, &params).unwrap();
        assert_eq!(ok(&mut s, "SHOW app.tenant"), ["42"]);
        // without a password too, a login keeps to its database; the session
        // holds a value, so a body that could read it would answer `app`
        assert_eq!(ok(&mut s, "SELECT current_database()"), ["app"]);
        for sql in DATABASE_BY_NAME {
            let want = Err(unknown("spg.database"));
            assert_eq!(q(&mut s, sql), want, "{user}: {sql}");
            assert_eq!(extended(&mut s, sql, &[]), want, "{user}: {sql}");
        }
        if user == "admin" {
            let said = q(&mut s, "INSERT INTO stamping VALUES ('')");
            assert_eq!(said, Err(unknown("spg.database")));
        }
        assert_eq!(ok(&mut s, "SELECT current_database()"), ["app"]);
    }
}

/// A follower's sessions are network clients' too.
#[test]
fn a_followers_connection_does_not_start_with_an_internal_name() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_pgwire()
        .spawn();
    let _primary = common::ChildGuard(child);
    let mut p = connect(&addrs.pgwire.unwrap());
    ok(&mut p, "CREATE TABLE t (v int)");
    ok(&mut p, "INSERT INTO t VALUES (7)");
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env("SPG_FOLLOW_OF", addrs.repl.unwrap())
        .with_pgwire()
        .spawn();
    let _follower = common::ChildGuard(child);
    let pg = addrs.pgwire.unwrap();
    let mut f = connect(&pg);
    let applied = common::wait_until(Duration::from_secs(30), || {
        q(&mut f, "SELECT v FROM t").is_ok_and(|rows| rows == ["7"])
    });
    assert!(applied, "the follower applied no write of the primary");
    for params in [
        [("options", "-c spg.database=x1")],
        [("spg.database", "x1")],
    ] {
        let err = startup(&pg, "admin", &params).map(|_| ());
        let err = err.expect_err(params[0].0);
        assert!(err.contains("FATAL") && err.contains("42704"), "{err}");
        let text = "unrecognized configuration parameter \"spg.database\"";
        assert!(err.contains(text), "{err}");
    }
}

/// Every way a statement could reach the session's database as a setting.
const DATABASE_BY_NAME: &[&str] = &[
    "SET spg.database = 'x'",
    "SHOW spg.database",
    "RESET spg.database",
    "SELECT set_config('spg.database', 'x', false)",
    "SELECT current_setting('spg.database')",
    "SELECT its_database()",
];

/// What the body of an `INSTEAD OF` trigger queries is read by a second engine.
const STAMP: &str = "CREATE FUNCTION stamp() RETURNS trigger LANGUAGE plpgsql AS \
     $$ BEGIN NEW.v := (SELECT current_setting('spg.database')); RETURN NEW; END $$";

/// A body's engine is a copy of the session's.
const ITS_DATABASE: &str = "CREATE FUNCTION its_database() RETURNS text LANGUAGE plpgsql AS \
     $$ BEGIN PERFORM 1 FROM pg_class; RETURN current_setting('spg.database'); END $$";

/// The SQLSTATE and text a native connection's statement is refused with.
fn native_err(s: &mut TcpStream, sql: &str) -> String {
    let mut out = Vec::new();
    spg_wire::encode(&spg_wire::build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut said = None;
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let op = spg_wire::Op::from_byte(header[4]).unwrap();
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).unwrap();
        match op {
            spg_wire::Op::ErrorResponse | spg_wire::Op::Error => {
                let frame = spg_wire::Frame { op, payload };
                return spg_wire::parse_error_response(&frame).unwrap().to_string();
            }
            spg_wire::Op::CommandComplete => {
                return format!("no refusal, {said:?}");
            }
            _ => said = Some(String::from_utf8_lossy(&payload).into_owned()),
        }
    }
}

/// A native connection names no database, so its session holds no value and
/// `its_database()` is refused whether or not a body's engine knows that it
/// serves clients; the PostgreSQL port's test shows that.
#[test]
fn a_native_connection_does_not_name_its_database_by_a_setting() {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&unique_dir().join("d.spgdb"))
        .spawn();
    let _child = common::ChildGuard(child);
    let mut s = common::connect_to(&addrs.native);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let made = native_err(&mut s, ITS_DATABASE);
    assert!(made.starts_with("no refusal"), "{made}");
    let text = "unrecognized configuration parameter \"spg.database\"";
    // `set_config` sets nothing over this protocol, it only answers its value
    let set = DATABASE_BY_NAME
        .iter()
        .filter(|q| !q.contains("set_config"));
    for sql in set {
        let said = native_err(&mut s, sql);
        assert!(said.contains(text), "{sql}: {said}");
    }
}

#[test]
fn an_open_mysql_connection_does_not_name_its_database_by_a_setting() {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&unique_dir().join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _child = common::ChildGuard(child);
    let mysql = addrs.mysqlwire.unwrap();
    for user in ["admin", ""] {
        let mut s = common::connect_to(&mysql);
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        my::read_packet(&mut s);
        let hello = my::build_handshake_response(user, &[], "mysql_native_password");
        my::write_packet(&mut s, 1, &hello);
        assert_eq!(my::read_packet(&mut s).1[0], 0x00);
        for sql in ["SET spg.database = 'x1'", "SELECT @@spg.database"] {
            let (code, state, said) = err_of(&mut s, sql);
            assert_eq!((code, state.as_str()), (1193, "HY000"), "{user}: {sql}");
            assert_eq!(said, "Unknown system variable 'spg.database'");
        }
    }
}

#[test]
fn a_server_does_not_boot_with_an_internal_name() {
    for name in ["__spg_current_role", "spg.database"] {
        let mut child = common::ServerBuilder::new()
            .arg("-c")
            .arg(format!("{name}=postgres"))
            .arg_path(&unique_dir().join("d.spgdb"))
            .with_pgwire()
            .spawn_expecting_startup_failure();
        let by = std::time::Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < by {
            std::thread::sleep(Duration::from_millis(50));
        }
        let ended = child.try_wait().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(ended.is_some_and(|status| !status.success()), "{name}");
    }
}

/// A MySQL connection logged in with a password.
pub(crate) fn mysql_login(addr: &str, user: &str) -> TcpStream {
    mysql_login_as(addr, user, None)
}

/// [`mysql_login`], naming the database `db`.
pub(crate) fn mysql_login_to(addr: &str, user: &str, db: &str) -> TcpStream {
    mysql_login_as(addr, user, Some(db))
}

fn mysql_login_as(addr: &str, user: &str, db: Option<&str>) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let (_, greeting) = my::read_packet(&mut s);
    let resp = my::mysql_native_response(&my::extract_scramble(&greeting), "pw");
    let plugin = "mysql_native_password";
    let mut payload = my::build_handshake_response(user, &resp, plugin);
    if let Some(db) = db {
        // the database's name goes before the plugin's
        payload = my::build_handshake_response(user, &resp, &format!("{db}\0{plugin}"));
        // CLIENT_CONNECT_WITH_DB
        payload[0] |= 0x08;
    }
    my::write_packet(&mut s, 1, &payload);
    let (_, p) = my::read_packet(&mut s);
    assert_eq!(p[0], 0x00, "{user} could not log in: {p:?}");
    s
}

#[test]
fn a_mysql_connection_does_not_know_an_internal_name() {
    let (_child, _, mysql) = server();
    for user in ["eve", "su"] {
        let mut s = mysql_login(&mysql, user);
        for name in NAMES {
            let mut said = vec![
                format!("SET {name} = 'su'"),
                format!("SET SESSION {name} = 'su'"),
                format!("SET @@session.{name} = 'su'"),
                format!("SET @@global.{name} = 'su'"),
                format!("SET @@persist.{name} = 'su'"),
                format!("SET `{name}` = 'su'"),
                format!("SELECT @@{name}"),
                format!("SET @x = @@{name}"),
            ];
            if !name.contains('.') {
                said.push(format!("SET @@{name} = 'su'"));
                said.push(format!("SET @a = 1, {name} = 'su'"));
                said.push(format!("SET sql_mode = '', {name} = 'su'"));
            }
            for sql in said {
                let want = (
                    1193,
                    "HY000".to_string(),
                    format!("Unknown system variable '{name}'"),
                );
                assert_eq!(err_of(&mut s, &sql), want, "{user}: {sql}");
            }
            assert_eq!(query_scalar(&mut s, "SELECT current_user()"), user);
        }
        // taken for a scope the server does not have, and set nowhere
        exec_ok(&mut s, "SET @@spg.database = 'su'");
        let unset = query_rows(&mut s, "SELECT database() IS NULL");
        assert_eq!(unset, [[Some("1".to_string())]]);
        exec_ok(&mut s, "SET @__spg_current_role = 'mine'");
        assert_eq!(query_scalar(&mut s, "SELECT @__spg_current_role"), "mine");
        assert_eq!(query_scalar(&mut s, "SELECT current_user()"), user);
        let listed = query_rows(&mut s, "SHOW VARIABLES");
        assert!(listed.len() > 30, "{}", listed.len());
        let own = |r: &&Vec<Option<String>>| r[0].as_ref().unwrap().contains("spg");
        assert_eq!(listed.iter().find(own), None);
    }
}
