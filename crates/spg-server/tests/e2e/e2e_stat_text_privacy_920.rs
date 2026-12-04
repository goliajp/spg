//! 9.2.0 — another role's statement text is hidden from a role that may
//! not read all statistics.
//!
//! `pg_stat_activity`, `spg_stat_activity`, `spg_stat_query` and
//! `pg_stat_statements` showed every session's and statement's text to any
//! logged-in role, `ALTER ROLE … PASSWORD` included. Measured on
//! PostgreSQL 18.6 with password logins: a role sees another role's session
//! with `query` = `<insufficient privilege>` and state, timestamps, wait
//! event, client address and port and backend_type NULL, unless it is a
//! superuser, holds the privileges of `pg_read_all_stats` (`pg_monitor`
//! included), or holds the other role's privileges (itself, or an
//! inheriting member of it: a member WITH INHERIT FALSE does not). Its own
//! sessions it always sees.

use std::time::Duration;

use crate::common;
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};

const HIDDEN: &str = "<insufficient privilege>";
const BOB_SLEEP: &str = "SELECT 'bob secret', pg_sleep(15)";

#[test]
fn another_roles_statement_text_needs_stats_privileges() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut admin = connect(&addr);
    for sql in [
        "CREATE ROLE alice LOGIN PASSWORD 'pw'",
        "CREATE ROLE bob LOGIN PASSWORD 'pw'",
        "CREATE ROLE carol LOGIN PASSWORD 'pw'",
        "GRANT bob TO carol",
        "CREATE ROLE dave LOGIN PASSWORD 'pw'",
        "GRANT bob TO dave WITH INHERIT FALSE",
        "CREATE ROLE stats LOGIN PASSWORD 'pw'",
        "GRANT pg_read_all_stats TO stats",
        "CREATE ROLE mon LOGIN PASSWORD 'pw'",
        "GRANT pg_monitor TO mon",
        "CREATE ROLE boss SUPERUSER LOGIN PASSWORD 'pw'",
        "CREATE TABLE bob_t (a int)",
        "GRANT INSERT ON bob_t TO bob",
    ] {
        ok(&mut admin, sql);
    }
    // bob: one recorded statement, then one running while the others look
    let mut bob = scram_login(&addr, "bob", "pw");
    bob.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    ok(&mut bob, "SET application_name = 'bobapp'");
    ok(&mut bob, "INSERT INTO bob_t VALUES (7)");
    let bob_pid = ok(&mut bob, "SELECT pg_backend_pid()").remove(0);
    let sleeping = std::thread::spawn(move || q(&mut bob, BOB_SLEEP));
    let activity = format!(
        "SELECT usename, application_name, coalesce(state, 'NULL'), query, \
         backend_type IS NULL, client_port IS NULL, backend_start IS NULL, \
         query_start IS NULL, wait_event IS NULL FROM pg_stat_activity WHERE pid = {bob_pid}"
    );
    let shown = format!("bob|bobapp|active|{BOB_SLEEP}|f|f|f|f|f");
    let hidden = format!("bob|bobapp|NULL|{HIDDEN}|t|t|t|t|t");
    assert!(
        common::wait_until(Duration::from_secs(10), || {
            q(&mut admin, &activity).is_ok_and(|r| r == [shown.as_str()])
        }),
        "{:?}",
        q(&mut admin, &activity)
    );
    let spg_activity = format!("SELECT current_sql FROM spg_stat_activity WHERE pid = {bob_pid}");
    // recorded texts are normalised (lowercase, literals as $n)
    let stat_query =
        "SELECT count(*) FROM spg_stat_query WHERE sql = 'insert into bob_t values ($1)'";
    let statements =
        "SELECT count(*) FROM pg_stat_statements WHERE query = 'insert into bob_t values ($1)'";
    // what is hidden of a recorded statement: its text and its queryid
    let placeholders = "SELECT count(*), count(queryid) FROM pg_stat_statements \
                        WHERE query = '<insufficient privilege>'";
    let seen = |user: &str| {
        let mut s = scram_login(&addr, user, "pw");
        let own = ok(
            &mut s,
            "SELECT usename, state, query FROM pg_stat_activity WHERE pid = pg_backend_pid()",
        );
        assert_eq!(
            own,
            [format!(
                "{user}|active|SELECT usename, state, query FROM pg_stat_activity WHERE pid = \
                 pg_backend_pid()"
            )],
            "{user} sees its own session"
        );
        [
            ok(&mut s, &activity).join(";"),
            ok(&mut s, &spg_activity).join(";"),
            ok(&mut s, stat_query).join(";"),
            ok(&mut s, statements).join(";"),
            ok(&mut s, placeholders).join(";"),
        ]
    };
    for user in ["alice", "dave"] {
        let got = seen(user);
        assert_eq!(got[..4], [hidden.as_str(), HIDDEN, "0", "0"], "{user}");
        assert!(
            got[4].ends_with("|0") && got[4] != "0|0",
            "{user}: {}",
            got[4]
        );
    }
    for user in ["boss", "stats", "mon"] {
        let visible = [shown.as_str(), BOB_SLEEP, "1", "1", "0|0"];
        assert_eq!(seen(user), visible, "{user}");
    }
    // a member of bob, and bob in another session, see bob's; the readers'
    // own statements before them are hidden from them
    for user in ["carol", "bob"] {
        let got = seen(user);
        assert_eq!(got[..4], [shown.as_str(), BOB_SLEEP, "1", "1"], "{user}");
        assert!(
            got[4].ends_with("|0") && got[4] != "0|0",
            "{user}: {}",
            got[4]
        );
    }
    sleeping.join().unwrap().expect("bob's pg_sleep");
}
